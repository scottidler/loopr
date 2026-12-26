# Planning Doc: Make whitespace skip what git ignores

**Author:** Scott A. Idler
**Date:** 2026-12-19
**Status:** Approved
**Review Passes Completed:** 5/5

> Scope of this Plan: Phases 1 and 2 only. Phase 3 (the comparison across other repos), the release, and every follow-up in another repo are done outside this Plan. Mentions of them below are background.

## Summary

`whitespace` walks every file under a target except the `exclude-paths` globs. No `.gitignore` support, so `--check` fails on gitignored generated output (`mutants.out/`). Fix: walk with the `ignore` crate (git's ignore rules), add back tracked files git's rules would hide, on by default, `--no-gitignore` for today's walk. Safety property: the new eligible file set is a subset of today's, and it equals git's own answer (`git check-ignore`) on every lint repo before release.

## Problem Statement

### Background

- `rules/general.md` requires `whitespace -r --check` in every lint task. `--check` exits 1 on trailing whitespace; bare `whitespace -r` rewrites and exits 0, never gates.
- Exclusions today: `exclude-paths` / `exclude-files` globs from `~/.config/whitespace/whitespace.yml` (deployed from `scottidler/dotfiles`). No `.gitignore` support.
- `scottidler/claude` `.otto.yml` lint works around it: tars `git ls-files --cached --others --exclude-standard` into a temp dir, checks the copy.
- Source: `docs/handoff/gitignore-aware-walk.md` (Scott's handoff, 2026-12-19).

### Problem

`whitespace -r --check` reports gitignored generated files as lint failures. Measured 2026-12-19, read-only, `whitespace` v0.2.0, over the 125 `~/repos` paths whose `.otto.yml` runs `whitespace -r` (124 repos plus one stale worktree, `scottidler/.wt-dotfiles-user-unit-failure-visibility`, dropped from Phase 3):

- 120 exit 0, 5 exit 1
- `scottidler/rkvr`, `scottidler/multi-account-github-mcp`: only gitignored files. A copy holding only `git ls-files --cached --others --exclude-standard` exits 0 for both.
- `scottidler/claude`: fails on the raw tree; its lint workaround already hides that
- `scottidler/paii`, `scottidler/paii-build-version`: a tracked file; not this doc's problem

Adding `mutants.out/**` to `exclude-paths` fixes two repos and leaves the next generated directory to fail the same way.

### Goals

- Inside a git repo, a file git ignores is never scanned or rewritten, unless it is tracked or the user names it (or a parent dir) as a target
- A tracked file is always scanned, even when a `.gitignore` pattern matches it (git never ignores tracked files)
- Never scan or rewrite a file that today's walk skips (subset)
- Today's walk outside a git repo, and behind `--no-gitignore`

### Non-Goals

- Changing `exclude-paths` / `exclude-files` semantics or default lists (excluded)
- `exclude-paths` re-including what git ignores (excluded: no use case)
- Tracked-only scanning (excluded: untracked, not-ignored files get scanned, same as `git ls-files --others --exclude-standard`)
- Reading `.ignore` / `.rgignore` files (excluded: the flag says gitignore, so git's rules only)
- Filtering a named root that git ignores (excluded: naming it is explicit intent, same as `rg` / `fd`)
- Dropping the `scottidler/claude` workaround, cleaning the `paii` files, switching the other lint tasks to `--check` (parked: follow-ups in other repos after release; see Blast Radius)

## Proposed Solution

### Overview

`collect_files_counted` builds an `ignore::WalkBuilder` in place of `walkdir::WalkDir`. Git rules prune first. In a git repo, a second source adds back tracked files the rules hid (`git ls-files -c -i --exclude-standard`). The existing `exclude-paths` prune and per-file filter chain run unchanged on the union.

### Architecture

Walker settings (`ignore` 0.4.x `WalkBuilder`, source read at 0.4.34):

| Setting | Value | Why |
|---|---|---|
| `git_ignore`, `git_exclude`, `git_global` | `gitignore` flag | `.gitignore`, `.git/info/exclude`, global excludes file: git's full view |
| `parents` | `gitignore` flag | a subdir target still honors the repo-root `.gitignore` |
| `require_git` | `true` (default) | outside a repo no git rule applies; non-git dirs keep today's walk |
| `ignore` (`.ignore` files) | `false` | not git's rules |
| `hidden` | `false` | today scans dotfiles; keep it (`.git/` stays pruned by `exclude-paths`) |
| `follow_links` | `false` (default) | today skips symlinks |
| `max_depth` | `Some(1)` when not recursive | same as today |
| `filter_entry` | `exclude-paths` match | same prune as today's `filter_entry` |

`--no-gitignore` sets every git and parent switch to `false` and skips the add-back: today's walk, through the same crate.

**Tracked add-back.** The `ignore` crate never reads the git index, so a tracked file matching a `.gitignore` pattern drops out. Measured: `tatari-tv/pagerduty-cli` tracks `.github/workflows/ci.yml` and three more under a `workflows/` pattern (`git ls-files -c -i --exclude-standard` lists all four). Fix, only when the gitignore switch is on:

- Root inside a git work tree (a `.git` dir or file at the root or an ancestor): run `git -C <root> ls-files -z -c -i --exclude-standard -- .`. Paths come back relative to the root.
- Non-recursive: keep only paths with no `/`.
- Each path joins the walk results, deduplicated, then the same `exclude-paths` (with ancestors) and `should_process_file` filters.
- `git` missing, or a non-zero exit, inside a work tree: one walk error. Fail closed: the add-back cannot be skipped silently.
- Not a work tree: no `git` call.

Subset guarantee. Today's walk visits every non-excluded file, so the walk results and the add-back are both subsets of it. Gaps between `ignore` and `walkdir`, each closed:

1. **Root never filtered.** `skip_entry` returns early at depth 0 (`walk.rs`), so `filter_entry` never sees the root. Today `walkdir`'s `filter_entry` prunes an excluded root: probed `whitespace -r --check /var/tmp/ws-probe/build` (dirty file inside) -> exit 0, no output. Fix: check `is_excluded_path` on the root first, return `(vec![], 0)`.
2. **`-` root.** `ignore` reads a `-` path as stdin (`walk.rs`, `p == Path::new("-")`). Fix: rewrite a root of exactly `-` to `./-` before building the walker.
3. **Hidden files.** Skipped by default in `ignore`; set `hidden(false)`.

Error handling:

- An ignore file that fails to parse: a parent dir's error comes back as an `Err` item; a child dir's error rides on that dir's `Ok` entry as `DirEntry::error()`. Today's loop `continue`s on directories first, so read `entry.error()` before the directory skip. Both count as walk errors, with a `warn!`.
- An ignore file that cannot be read: the crate drops the I/O error (`create_gitignore`, "I/O errors are ignored."). Not detectable through the crate. Known limit, recorded under Risks.

### Data Model

- `Cli`: new `--no-gitignore` bool (`src/cli.rs`). CLI only, no config key: config says what rules look like, flags say whether they run (`rules/general.md`).
- `RuntimeConfig`: new `gitignore: bool` (`= !cli.no_gitignore`), `src/config.rs`.
- `FileWalker`: new `gitignore: bool` field. `FileWalker::new` defaults it to `true`; `with_gitignore(bool)` sets it. `process_directory` (`src/lib.rs`) passes `runtime_config.gitignore`.

### API Design

```rust
// src/walker.rs
impl<F: FileSystem> FileWalker<F> {
    pub fn new(config: Arc<Config>, fs: Arc<F>) -> Self;          // gitignore: true
    pub fn with_gitignore(self, gitignore: bool) -> Self;
    pub fn collect_files_counted(&self, root: &Path, recursive: bool) -> Result<(Vec<PathBuf>, usize)>;
}

// free fn: WalkBuilder::filter_entry needs a 'static closure, so it cannot borrow &self
fn is_excluded_path(exclude_paths: &[String], path: &Path) -> bool;

// tracked files matching an ignore pattern; None outside a work tree, Err when git fails inside one
fn tracked_ignored(root: &Path) -> Result<Option<Vec<PathBuf>>>;
```

The closure captures an `Arc<Config>` clone. Match logic unchanged.

### Implementation Plan

#### Phase 1: Swap the walker and add back tracked files
**Model:** opus
- `cargo add ignore` (not from memory). Drop the direct `walkdir` dependency if nothing else in `src/` uses it.
- Rewrite `collect_files_counted` per Architecture: root exclusion check, `-` rewrite, `entry.error()` read before the directory skip, tracked add-back.
- Move `is_excluded_path` to a free function over `&[String]`; `should_process_file` calls it.
- Add `--no-gitignore` (`src/cli.rs`), `RuntimeConfig::gitignore` (`src/config.rs`, plus `no_gitignore` in every literal `Cli` in its tests), `FileWalker::with_gitignore`, wiring in `process_directory` (`src/lib.rs`).
- Unit tests in `src/walker.rs`, each in a `tempfile` dir with its own `git init`, asserting only on repo-local rules (`.gitignore`, `.git/info/exclude`). Fixture names stay off common global-exclude lists (`gen/`, not `target/`). One guard per test, so each guard has its own failing test:
  - `gitignored_dir_is_skipped`
  - `no_gitignore_scans_ignored_dir`
  - `tracked_ignored_file_is_still_found` (commit `gen/keep.txt`, then ignore `gen/`)
  - `tracked_dotfile_still_found`
  - `non_git_dir_scans_everything`
  - `excluded_root_yields_nothing` (the depth-0 gap)
  - `dash_root_is_a_path_not_stdin`
  - `malformed_child_gitignore_counts_an_error` (a bad glob, e.g. `a[`, in `sub/.gitignore`)
  - `subdir_root_honors_repo_gitignore` (`parents`)
- Existing walker tests stay green unchanged.
- **Success criteria:**
  - `cargo test --lib walker` passes, nine new tests included
  - `otto ci` exits 0

#### Phase 2: End-to-end tests, CI
**Model:** sonnet
- New `tests/gitignore.rs`, same shape as `tests/check.rs`. Every `Command` sets `HOME`, `XDG_CONFIG_HOME` and `XDG_DATA_HOME` to an empty temp dir, `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_SYSTEM=/dev/null`: no user excludes, `whitespace.yml` or git config touches the result. Fixtures: temp dir with `git init`.
  - `ignored_dirty_file_check_exits_zero`
  - `ignored_dirty_file_fixer_leaves_it` (plain `-r`, ignored file byte-identical after)
  - `tracked_ignored_dirty_file_check_exits_one`
  - `same_file_not_ignored_check_exits_one`
  - `no_gitignore_flag_check_exits_one`
  - `non_git_dir_check_exits_one` (dirty file, no `.git`; asserts no `.git` ancestor first, failing loudly rather than passing on the wrong tree)
  - `tracked_dotfile_check_exits_one`
- `.otto.yml` `lint`: `whitespace -r` -> `whitespace -r --check` (`rules/general.md`). On main this exits 0 on this repo with the installed v0.2.0.
- `.github/workflows/ci.yml`: hosted CI installs whitespace `v0.1.6` (the `whitespace-version` default in `rust-ci.yml@v2.4.2`), which has no `--check`. Pass `whitespace-version: "v0.2.0"` to the `rust-ci` job.
- `docs/architecture.md` File Walker section: names the `ignore` crate, the gitignore default, the tracked add-back.
- **Success criteria:**
  - `cargo test --test gitignore` passes all seven tests
  - `rg -c 'whitespace-version: "v0.2.0"' .github/workflows/ci.yml` prints `1` (observed on main: no match, `rg` exits 1). Hosted CI runs on the push inside `bump release`, which waits for green before tagging; the build itself pushes nothing.

## Acceptance Criteria

- [ ] `target/release/whitespace --help | rg -c -- '--no-gitignore'` prints `1`
  - Observed on main: no match, `rg` exits 1. Cannot pass until Phase 1 adds the flag.
- [ ] `cargo test --test gitignore` passes all seven tests
  - Observed on main: `error: no test target named 'gitignore'`; available: `check`, `version`. Phase 2 builds it.
## Resolved Decisions

- 2026-12-19, agent: default on, `--no-gitignore` opt-out. A lint run wants git's view. CLI flag only, per `rules/general.md` (config says what, flags say whether).
- 2026-12-19, agent: git rules prune first, then `exclude-paths` / `exclude-files`. `exclude-paths` cannot re-include an ignored file.
- 2026-12-19, agent: untracked, not-ignored files get scanned. Matches `git ls-files --cached --others --exclude-standard`, the `scottidler/claude` workaround's set.
- 2026-12-19, agent: hidden files still scanned (`hidden(false)`), as today.
- 2026-12-19, panel round 1 (staff-engineer finding, verified on `tatari-tv/pagerduty-cli`): tracked files matching an ignore pattern stay in scope, through the `git ls-files -c -i` add-back. A lint gate that silently drops tracked files is a coverage hole. Costs a `git` call inside work trees, failing closed.
- 2026-12-19, panel round 1: a named root git ignores is still walked (depth 0 is never filtered by `ignore`). Explicit intent, as in `rg` / `fd`; still a subset of today. Goal 1 reworded to say so.
- 2026-12-19, panel round 1: fail closed on ignore-file parse errors, both `Err` items and `DirEntry::error()`. Read errors are dropped inside the crate: a documented limit, not a claim. This also applies in a non-git dir that holds a malformed `.gitignore`, where today exits 0: accepted, since a broken ignore file is a defect worth surfacing.
- 2026-12-19, panel round 1: Phase 3 proves the subset with file lists against `git check-ignore`, not exit codes. Exit codes cannot show lost coverage.
- 2026-12-19, panel round 1: hosted CI pins `whitespace-version: "v0.2.0"` with the lint switch, since the reusable's default `v0.1.6` has no `--check`.
- 2026-12-19, agent: minor bump, since the default scanned set changes. Version cut at release, not named here.

## Alternatives Considered

### Alternative 1: Add `mutants.out/**` to `exclude-paths`
- **Description:** one more glob in the dotfiles config
- **Pros:** no code change
- **Cons:** next generated directory fails the same way; list grows by hand forever
- **Why not chosen:** treats the symptom, not the class

### Alternative 2: Take the whole file list from `git ls-files`
- **Description:** in a repo, the eligible set is `git ls-files --cached --others --exclude-standard`
- **Pros:** exactly git's answer, tracked-ignored included
- **Cons:** loses submodule contents (gitlinks list as one path; `--recurse-submodules` cannot combine with `--others`), which today's walk scans; one code path for git dirs and another for non-git dirs
- **Why not chosen:** breaks today's coverage of submodules. The `ignore` walk plus a small `ls-files -c -i` add-back keeps both.

### Alternative 3: Filter `walkdir` results with `ignore::gitignore::Gitignore` matchers
- **Description:** keep `walkdir`, build per-directory gitignore matchers by hand
- **Pros:** smallest diff to the loop
- **Cons:** re-implements nested `.gitignore` stacking, parent discovery, global-file lookup; `WalkBuilder` already does all three. Same tracked-file gap.
- **Why not chosen:** more code, same behavior

### Alternative 4: Read the index in-process (`gix` / `git2`)
- **Description:** add back tracked-ignored files without spawning `git`
- **Pros:** no `git` binary dependency
- **Cons:** a large dependency for one list; `git2` drags in libgit2
- **Why not chosen:** `git` is on every machine that runs these lint tasks; the call runs only inside a work tree and fails closed

## Technical Considerations

### Dependencies
- Adds `ignore` (BurntSushi; pulls `walkdir`, `globset`, `same-file`, `crossbeam-deque`). `otto deny` checks it against `deny.toml`.
- Runtime: `git` on PATH when a target sits inside a git work tree and `--no-gitignore` is off.

### Blast Radius
- Code: this repo only.
- Behavior: every machine that installs the release. `whitespace -r` (the fixer) stops rewriting untracked gitignored files. Intended, and a subset of today's writes.
- Ship order:
  1. This repo releases.
  2. Install from this repo: `~/.cargo/.crates2.json` today names the old `scottidler/whitespace` checkout as the source.
  3. Follow-ups, each its own change in its own repo: drop the `scottidler/claude` tar workaround; clean the two `paii` files; switch the remaining lint tasks to `--check`; bump the `whitespace-version` default in `tatari-tv/github-actions-public` `rust-ci.yml` once this release exists.

### Performance
- `ignore`'s single-threaded `Walk` costs about what `walkdir` does, plus one read per `.gitignore`. It prunes whole ignored trees (`mutants.out/`, untracked build dirs). One `git ls-files` per target inside a work tree. Not asserted: Phase 3 records wall time for both binaries.

### Security
- The fixer writes fewer files than today; no new write path. Ignore files are read, never executed. `git` runs with fixed arguments, the root passed via `-C`, no shell.

### Testing Strategy
- Walker semantics: unit tests, one guard each (Phase 1). Exit codes end to end, user config isolated (Phase 2). Read-only 124-repo file-list differential against `git check-ignore` (Phase 3).

## Risks and Mitigations

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| `ignore` scans an explicitly named excluded root that today skips | High without the fix | Med | explicit root check; `excluded_root_yields_nothing` |
| Tracked files matching an ignore pattern drop out of coverage | High without the fix (pagerduty-cli) | High | `ls-files -c -i` add-back; `tracked_ignored_file_is_still_found`; Phase 3 oracle |
| An unreadable `.gitignore` is silently treated as empty | Low | Low | crate limit, documented; Phase 3 oracle catches any repo where it changes the set |
| A repo `.gitignore` has a pattern `globset` rejects, so `--check` newly fails | Low | Med | fail closed by decision; Phase 3 differential surfaces any |
| A `.jj`-only repo: `ignore` applies git rules but `git ls-files` cannot run | Low | Low | `ignore` treats `.jj` as a repo marker; the add-back runs only on a `.git` marker, so such a repo just skips it; Phase 3 lists any |
| Hosted CI lint breaks on `--check` | High without the pin | Med | `whitespace-version: "v0.2.0"` in `ci.yml` (Phase 2 criterion); `bump release` refuses to tag until hosted CI is green |
| Tests pick up the developer's git or whitespace config | Med | Low | env isolation in every `Command`; repo-local fixtures |

## Open Questions

None.
