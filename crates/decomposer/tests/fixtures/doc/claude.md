# Planning Doc: Em-dash lint over every tracked file

**Author:** Scott Idler
**Date:** 2026-12-18
**Status:** Approved
**Review Passes Completed:** 5/5

## Summary

- `otto lint` checks for em-dashes (U+2014) only in a hand-kept `FILES` list in `.otto.yml`. A file nobody added is never checked.
- Replace the list with `git grep` over every tracked regular text file, minus vendored third-party skills, run by a tested `bin/emdash-lint`.
- Clean the 60 Scott-authored files that carry 555 em-dashes today, so the wider check lands green.

## Problem Statement

### Background

- `rules/safety.md` Formatting: no em-dashes anywhere, source code included. "A convention with no lint re-accumulates."
- The setup-audit program (`docs/design/2026-09-13-setup-audit-program.md`) grew the `.otto.yml` `FILES` list chunk by chunk. Audit finding M3 (comment above the `lint` task): five edited files escaped because they were not on the list.
- Handoff: `docs/handoff/emdash-lint-glob.md`. The baton queues no chunk for this (G-J cover other items), so this doc stands alone.

### Problem

- Coverage depends on a person adding each file. That is the "enforced by a list" failure the rest of this repo replaced with mechanical checks.
- The list fails open a second way: 10 of its entries name deleted files. `rg` exits 2 on a missing path, `if rg ...` reads 2 as "no match", so the check passes.
- `otto lint` is red on `main` today for an unrelated reason: the plan-plugin rollback-baseline check still pins the old pipeline files, most of which were deleted on 2026-11-28 (`6d7b879`, `16ef23b` among five commits). No em-dash work can be proven green until that stale check goes.

### Goals

- Every tracked regular text file is checked, with no per-file list.
- Exemptions fail closed: a missing exemption causes a false alarm, never a missed dash.
- An exemption naming a path that is not tracked fails lint.
- `otto lint` exits 0 on a clean checkout of the branch after the change.

### Non-Goals

- **Excluded:** rewriting vendored third-party skills. They are upstream copies; editing them forks them.
- **Excluded:** symlinks. `git grep` does not follow them; the 51 tracked skill symlinks point at clones outside this repo, and the other is `CLAUDE.md`. Intended.
- **Excluded:** changing the whitespace step's file set (`--cached --others`). Different check, different trade-off.
- **Excluded:** deleting the dead `docs/design/2026-08-02-per-phase-verification-node-phase0-artifacts/` directory. It is `.md` only, so it passes the `docs/` markdown-only check; its dashes get cleaned like any other doc.
- **Excluded:** the red voice-guard test in `otto test` (see Resolved Decisions).
- **Excluded:** em-dash lints in other repos. This doc is `scottidler/claude` only.
- **Parked:** checking untracked files, and tracked files deleted or renamed in the working tree but not staged. Revisit if a dash ever lands through a file committed without `otto lint` running on it.

## Proposed Solution

### Overview

- `bin/emdash-lint`: one script, no arguments, no env overrides. `git grep -nIF $'\xe2\x80\x94'` over tracked files, with one pathspec exclude per entry of a hardcoded `EXEMPT` array.
- `bin/emdash-lint-test.sh`: copies the script into a scratch git repo and asserts exit codes. Copies the `bin/prose-report` + `bin/prose-report-test.sh` pattern.
- `.otto.yml` `lint` calls `bin/emdash-lint`; the `FILES` array and its `rg` call go. `otto test` runs the new test.

### Architecture

Why `git grep` over `rg "${FILES[@]}"` or `rg --files`:

- Tracked files only, read from the working tree: an unstaged edit to a tracked file is caught; untracked scratch (`emm.txt`, `may.txt` at the root) is not.
- Pathspec excludes (`:!path`) replace a list of files with a short list of directories.
- `-I` skips binaries. Exit codes: 0 match, 1 none, anything else an error.
- No argument-list limit (433 tracked files today, and growing).
- `-F $'\xe2\x80\x94'` matches the UTF-8 bytes, so it works in any locale and keeps the script free of the literal character. `-P '\x{2014}'` was the first draft; under `LC_ALL=C` it exits 128 (`code point value ... too large`).
  - Proven: `LC_ALL=C git grep -lIF $'\xe2\x80\x94' | wc -l` prints `73`, the same count as the literal search.

### Data Model

`bin/emdash-lint` holds one array, `EXEMPT`. Each entry carries its reason in a trailing comment. Vendored entries are skill directories copied verbatim from an upstream, per their import commits:

| Path | Kind | Source |
|---|---|---|
| `HOME/.claude/skills/gh-stack` | vendored dir | github/gh-stack (`1d7da7d`) |
| `HOME/.claude/skills/grill-with-docs` | vendored dir | mattpocock/skills @ f71bb97 (`e9273ef`) |
| `HOME/.claude/skills/diagnose` | vendored dir | mattpocock/skills @ f71bb97 (`e9273ef`) |
| `HOME/.claude/skills/improve-codebase-architecture` | vendored dir | mattpocock/skills @ f71bb97 (`e9273ef`) |
| `HOME/.claude/skills/zoom-out` | vendored dir | mattpocock/skills @ f71bb97 (`e9273ef`) |
| `HOME/.claude/skills/tdd` | vendored dir | mattpocock/skills @ f71bb97 (`e9273ef`) |
| `HOME/.claude/skills/bulk-classify` | vendored dir | classifier.dev `/skill.md` verbatim (`c20ce3d`) |
| `HOME/.claude/skills/karpathy-guidelines` | vendored dir | forrestchang/andrej-karpathy-skills @ c9a44ae (tree match, found in review) |

Stale check, per entry, before the grep: the entry must have a tracked `SKILL.md` (`git ls-files --error-unmatch <dir>/SKILL.md`). `[ -e ]` is not enough: it passes for `.` and for untracked paths.

### API Design

`bin/emdash-lint`, run from anywhere in the repo; it `cd`s to `git rev-parse --show-toplevel`:

| Exit | Meaning | Output |
|---|---|---|
| 0 | no em-dash in any checked file | nothing |
| 1 | at least one em-dash | `path:line:text` per matching line, then `N line(s) with an em dash` (lines, not occurrences) |
| 2 | an `EXEMPT` entry has no tracked `SKILL.md`, or `git grep` returned anything other than 0 or 1 | the stale entry, or git's own error text |

Deliberate occurrences: the files that must hold the character already write it as an escape (`HOME/.claude/hooks/emdash.sh`, `emdash-test.sh`, `HOME/.claude/skills/voice-guard/spec/emdash-cases.ts` carry 0 literals today). Rule for new ones: write `\x{2014}` | `\u{2014}` | `$'\u2014'`, per `rules/safety.md`. No allowlist.

### Replacement rules (Phases 2-4)

- Per site, by meaning, per `routed/voice.md`: colon, comma, parens, or a sentence split. Never a blanket `sed`.
- Inside YAML frontmatter (`description:` and other unquoted scalars), never introduce `: `. Use a comma, parens or a split. 8 non-vendored SKILL.md files carry a dash in frontmatter (`architect`, `create-repo`, `dotfiles`, `install-skills`, `ls-github-repos`, `mina`, `ottofile`, `staff-engineer`).
- A dash used as a missing-data marker (`anthropic-usage-report/archetype-report-template.html`) becomes `n/a`, not punctuation.
- A dash inside a quoted model response in an evidence file is disclosed, not silently changed (see Phase 2).

### Implementation Plan

Build location: a separate worktree on branch `emdash-lint-every-file`, created from `main` at `07dbee7`. The main checkout carries Scott's unrelated work (staged delete of `HOME/.claude/bin/subagent-status`, edits to `settings.json` and `scour/SKILL.md`, untracked files); `/plan:build`'s own `git switch -c` would carry that index into every phase commit. The worktree starts with a clean index, so "clean" below means the worktree's HEAD and working tree, which are the same thing there.

#### Phase 0: Remove the stale rollback-baseline check
**Model:** sonnet
- Delete the `PLAN_BASELINE` / `PLAN_OLD` / `PLAN_UNTRACKED` block and its comment from `.otto.yml` `lint`. Its premise (old files kept byte-identical as a rollback target) is gone: of the 25 files its paths covered at the baseline, 15 are deleted, 7 edited on purpose since, 3 unchanged.
- Leave `architect/` and `staff-engineer/` in place: live, and edited since (`abcd133`, `07dbee7`).
- **Success criteria:** `rg -c 'PLAN_BASELINE|PLAN_OLD|PLAN_UNTRACKED' .otto.yml` prints nothing and exits 1.

#### Phase 1: Checker and its test
**Model:** sonnet
- Write `bin/emdash-lint` per API Design. No env var or flag changes `EXEMPT`.
- Write `bin/emdash-lint-test.sh`: copy `bin/emdash-lint` into a scratch repo under `mktemp -d`, with a minimal tracked `SKILL.md` in every `EXEMPT` directory. Cases:
  - clean tree -> 0
  - em-dash in a new file, `git add`ed, never listed anywhere -> 1 (the M3 bite case)
  - em-dash in a tracked file, unstaged edit -> 1
  - em-dash inside an `EXEMPT` dir -> 0
  - escaped `\x{2014}` in a script -> 0
  - one `EXEMPT` dir removed from the index -> 2
  - em-dash in an untracked file -> 0 (documents the parked non-goal)
  - run under `LC_ALL=C` with a dash present -> 1
  - git error (run outside any repo) -> 2
- Add `bin/emdash-lint-test.sh` to `otto test`.
- Do NOT wire `bin/emdash-lint` into `otto lint` yet: the tree still carries dashes.
- **Success criteria:** `bash bin/emdash-lint-test.sh` exits 0 with all 9 cases passing; with the `git grep` line changed to `true`, it exits non-zero (break-the-code check).

#### Phase 2: Clean docs, rules, refs and README
**Model:** sonnet
- Files: `README.md`, the 10 under `docs/`, the 10 under `HOME/repos/.claude/` (rules and refs). Replacement rules above.
- `docs/design/2026-09-17-session-recall-phase0/evidence.md`: its caveat section says the one dash (in a quoted model response) is kept verbatim and must not be linted before deciding. Decision: replace it, and rewrite that caveat in the same edit to say the character was replaced on 2026-12-18 by this doc, with the verbatim original at commit `1bb70e8`.
- Other quoted evidence in `docs/design/` (verifier transcripts) gets the same per-site treatment. None of those files carries a fidelity notice.
- **Success criteria:** `git grep -lIF $'\xe2\x80\x94' -- README.md docs HOME/repos/.claude` prints nothing and exits 1; the lint frontmatter check (`awk 'FNR==1 && $0 != "---"'` over rules and routed) still prints nothing.

#### Phase 3: Clean skills and bin
**Model:** sonnet
- The 36 non-vendored files under `HOME/.claude/skills/`, plus `HOME/.claude/bin/gen-tools`. Replacement rules above.
- `gen-tools`: fix its own literal strings. Text it imports at run time (crate descriptions, `--help`) is out of scope.
- **Success criteria:** `bin/emdash-lint` lists only `HOME/.claude/hooks/block-draft-pr.sh` and `HOME/.claude/settings.json`; the set of SKILL.md files whose frontmatter fails `yq --front-matter=extract '.'` is unchanged (exactly the 4 that fail on `main`).

#### Phase 4: Clean the hook and settings.json
**Model:** sonnet
- `HOME/.claude/hooks/block-draft-pr.sh` (6 sites) and `HOME/.claude/settings.json` (10 sites: 9 in `autoMode.environment`, 1 in `autoMode.soft_deny`, the prod-namespace rule).
- The `soft_deny` entry is a live permission instruction to the auto-mode classifier. Pick its replacement for meaning; do not change any other word.
- Auto mode has denied edits of this repo's hooks and `settings.json` before (baton, 2026-09-26, `[Self-Modification]`). If denied, write the exact old -> new string pairs into this phase's implementation notes and stop for Scott to apply. Do not route around the denial.
- **Success criteria:** `bin/emdash-lint` exits 0; `jq empty HOME/.claude/settings.json` exits 0; `git show --stat HEAD` lists only the two files.

#### Phase 5: Wire the checker into lint
**Model:** sonnet
- Replace the `FILES=( ... )` array and its `rg` block in `.otto.yml` `lint` with `bin/emdash-lint`.
- Rewrite the comment above `lint`: drop "grows chunk by chunk"; name M3 and why a list cannot hold the rule.
- **Success criteria:** `rg -c 'FILES=\(' .otto.yml` prints nothing; `otto lint` exits 0; with a new file holding an em-dash `git add`ed, `otto lint` exits 1, and after removing it, exits 0.

## Acceptance Criteria

- [ ] `otto lint` exits 0 on the branch, in its worktree.
  - Observed on main: `otto lint` exits 1, rollback-baseline check. Fixed by Phase 0. Past it, the whitespace step is green on tracked files (`whitespace --check` on a `git ls-files` copy: rc 0); it is red in Scott's main checkout only from untracked `emm.txt` and `may.txt`, which the worktree does not have.
- [ ] A new file holding an em-dash, `git add`ed and named nowhere, makes `otto lint` exit 1.
  - Observed on main: cannot run as written yet; `otto lint` already exits 1 for the baseline reason, and the `FILES` check would pass the planted file (118 listed paths against 433 tracked files, `git ls-files | wc -l`). Phase 5 makes it hold.
- [ ] `bin/emdash-lint` exits 0, including under `LC_ALL=C`.
  - Observed on main: cannot run yet, Phase 1 builds it. Its query by hand with the 8 exempt dirs excluded: `LC_ALL=C git grep -lIF $'\xe2\x80\x94' -- . <excludes> | wc -l` prints `60` files; `git grep -ohIF ... | wc -l` prints `555` occurrences.
- [ ] `bash bin/emdash-lint-test.sh` exits 0, all 9 cases.
  - Observed on main: cannot run yet, Phase 1 builds it.
- [ ] `.otto.yml` holds no per-file em-dash list: `rg -c 'FILES=\(' .otto.yml` prints nothing.
  - Observed on main: prints `1`.

## Resolved Decisions

- 2026-12-18, **scope:** every tracked regular text file except vendored skill copies, excluded by directory. Vendored = imported verbatim from an upstream, per its import commit. Panel round 1 added `karpathy-guidelines`.
- 2026-12-18, **exempt list vs marker file:** array (Staff Engineer; the Architect preferred markers). A marker adds a file to an upstream copy; 8 rarely-changing dirs fit one array that fails closed.
- 2026-12-18, **no override:** `EXEMPT` has no env or flag override. Round 1 showed `EMDASH_LINT_VENDORED=.` would build `:!.` and hide every match.
- 2026-12-18, **byte match, not PCRE:** `-F $'\xe2\x80\x94'`. `-P '\x{2014}'` dies under `LC_ALL=C`.
- 2026-12-18, **deliberate occurrences:** escapes, no allowlist. Measured: the three files that need the character already use escapes.
- 2026-12-18, **`docs/design/` history:** cleaned, not excluded. `rules/safety.md` says scope is everything; git keeps the originals. The one file with a fidelity notice gets the notice rewritten with the original commit.
- 2026-12-18, **file set:** tracked only (`git grep`), not `--others`. Untracked scratch would turn lint red for files that never ship.
- 2026-12-18, **build in a worktree on a branch:** `/plan:build` never commits on the default branch, and the main checkout's index already holds an unrelated staged delete. Round 1 must-fix 1. This also removes Phase 4's index-only staging of `settings.json` (round 1 must-fix 2 is moot).
- 2026-12-18, **acceptance is `otto lint`, not `otto ci`:** `otto test` is red on `main` for an unrelated reason. `claude plugin test HOME/.claude/skills/voice-guard` fails one case, "a judge that throws fails open: the call runs and a catch row is logged", `timed out after 5000 ms`, on two runs in a row. Fixing it is outside this doc's ask; it is reported to Scott with the landing.
- 2026-12-18, **stale baseline check:** removed here (Phase 0). The em-dash work cannot be proven green while lint is red, and the plan-plugin doc already planned to remove it with the old files. Both seats agree.
- 2026-12-18, **rules startup probe dropped:** the four touched rules (`comments`, `rust`, `terraform`, `yaml`) load by path, not always-on, so a bare `claude -p` launch would not load them. The lint frontmatter check covers the load-bearing part.

## Alternatives Considered

### Alternative 1: Keep `FILES`, fail CI when a changed file is not listed
- **Pros:** small diff.
- **Cons:** still a list. Needs a diff base. Untouched files with dashes stay unchecked.
- **Why not chosen:** polices the list instead of removing it.

### Alternative 2: `rg` over the whole tree with `-g '!...'` globs
- **Pros:** same tool as other repos' lints.
- **Cons:** walks untracked files; honors `.gitignore`, not "tracked".
- **Why not chosen:** `git grep` gives tracked-only for free.

### Alternative 3: Marker file in each vendored skill (e.g. `upstream.md`)
- **Pros:** provenance lives with the copy.
- **Cons:** adds a file to an upstream copy; the checker has to discover markers.
- **Why not chosen:** see Resolved Decisions.

### Alternative 4: Index-only staging of `settings.json` in the main checkout
- **Pros:** no worktree.
- **Cons:** the build's own `git add` replaces the prepared blob; the index already holds a staged delete.
- **Why not chosen:** the worktree removes the problem instead of guarding it.

## Technical Considerations

### Dependencies
- `git grep -F`, `jq`, and `yq` (mikefarah, for the frontmatter comparison). All present on this host.

### Blast Radius
- This repo only. Cleaned files deploy through manifest symlinks. Prose changes only, plus wording in `gen-tools` output and in `settings.json` auto-mode strings, one of them the `soft_deny` prod-namespace rule.

### Security
- The `soft_deny` rule's meaning must not change; Phase 4 restricts the edit to the dash.

### Testing Strategy
- `bin/emdash-lint-test.sh` in `otto test`, with a break-the-code check in Phase 1.
- `otto lint` bite check in Phase 5.

### Rollout Plan
- Build lands as phase commits on `emdash-lint-every-file` in its worktree.
- Landing on `main` is Scott's step (this repo takes no PR, baton precedent): his uncommitted `settings.json` edits overlap Phase 4's file, so a fast-forward merge in the main checkout refuses until he commits or stashes them. All 10 changed strings are identical in `HEAD` and his working tree, so a stash pop after the merge applies cleanly.
- Push and the dotfiles deploy follow the landing.

## Risks and Mitigations

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| Blanket replacement garbles prose | Med | Med | Per-site rules; review the diff per file |
| A colon breaks a skill's frontmatter | Med | Med | Frontmatter rule; Phase 3 before/after `yq` comparison |
| Auto mode denies the hook / settings.json edits | Med | Low | Phase 4 stops and hands Scott the string pairs |
| The `soft_deny` rule changes meaning | Low | High | Dash-only edit, called out in Phase 4 |
| A new vendored skill with dashes turns lint red | Low | Low | Intended: add it to `EXEMPT` with its source |
| A vendored skill is later edited locally | Low | Low | Drop it from `EXEMPT` in the same commit |

## Open Questions

## References
- `docs/handoff/emdash-lint-glob.md`
- `.otto.yml` `lint` task
- `HOME/repos/.claude/rules/safety.md` Formatting
- `docs/design/2026-09-13-setup-audit-program.md`
- `docs/design/2026-10-29-plan-plugin.md` (rollback-baseline check, Phase 6)
- Panel round 1 synthesis: `~/.cache/review-panel/runs/1976d1d7/synthesis.md`
