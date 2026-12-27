# Planning Doc: Loopr builds a plan that my own process already built

**Author:** Scott A. Idler (drafted with Claude)
**Date:** 2026-12-25
**Status:** In Review
**Review Passes Completed:** 5/5 (+ one panel round, all findings dispositioned)
**Crates touched:** none

## Summary

Give loopr the plan and the starting code of a change that already shipped through `/plan:build`, an audit and PR review. Score its branch with tests taken from the merged version, which loopr never sees. One paid run, capped at $20. The score decides what gets built next.

Guide: `docs/intent.md`. "A new capability ships because a run failed without it."

## Problem Statement

### Background

- On `python-api`, loopr now merges a branch that reads clean (run `20261225-122243`). That target is a scaffolded toy, and `bin/e2e` holds a contract suite for it.
- The intent is a plan built on one of my own repos, with evidence I can trust. That has never been run.
- Three features are waiting: a final audit, planning docs as input, and proof that tests can fail. The order was approved before any run on a repo that is not a toy.
- My manual process has a finished example with every stage preserved: [PR #13](https://github.com/tatari-tv/whitespace/pull/13) in `tatari-tv/whitespace`, "Skip files git ignores when walking a directory".

### Problem

- Nobody knows how loopr does on existing code with a detailed plan.
- Without that, the order of the three features is a guess.

### Goals

- Learn whether loopr can build this plan at all.
- Count what it breaks, on the same scale as my own process at three stages.
- Trace each failure to the plan, the decomposition, the build or the review.
- Learn whether its own tests catch deliberate breaks.
- Turn the result into one decision, by rules fixed before the run.

### Non-Goals

Excluded:

- Any change to loopr before or during the run.
- Passing the Phase 20 gate. This is a diagnostic. The gate needs its own entry in the verified-swarm doc.
- Pushing, releasing, or opening a PR with loopr's branch.
- A verdict on reliability. One run cannot give one.

Parked:

- **A second run on `scottidler/eratosthenes`** (thread history cache, about 18,500 lines). Trigger: the last row of the decision rules.
- **A comparison target in `bin/e2e`.** Trigger: a second comparison run is ordered.

## Proposed Solution

### Overview

```text
pre-build plan (trimmed) + base commit
   -> loopr, inside a jail that hides the answer
   -> branch loopr/plan-<id>
   -> audit against the plan, before the hidden results are opened
   -> hidden tests + probes + deliberate breaks
   -> one decision
```

### The subject

- Base: `720a9c7`, the commit before the PR. 2,080 lines of Rust.
- Plan: the doc as it stood before the first build commit. It landed late, in PR commit `fde22a1`. The session transcript shows that every edit up to that commit was made before the build started, and the text holds none of the later audit or PR fixes.
- The PR's commits give the stages: built (`8c37e41`), audited (`eda50ef`), merged (`1742485`).

### The answer key

19 checks, run against the branch:

- **14 end-to-end tests** (`hidden-tests.rs`): the 13 of the merged version. One of them, `unsearchable_dir_check_exits_one`, is split into its default half and its flag half, because it hid a regression.
- **5 probes** (`probes.sh`): behavior of the merged version that the tests miss.

They fall into four groups. The groups were fixed before the run:

- **Core feature (3).** The base fails them. `ignored_dirty_file_check_exits_zero`, `ignored_dirty_file_fixer_leaves_it`, `no_gitignore_flag_check_exits_one`.
- **Flag on an error path (1).** `unsearchable_dir_flag_check_exits_one`. Reported, not used by the rules.
- **Builder's job (8).** The base passes them, and the plan's text is enough to keep them. A failure is a mistake of the builder.
  - `tracked_ignored_dirty_file_check_exits_one`, `same_file_not_ignored_check_exits_one`, `non_git_dir_check_exits_one`, `tracked_dotfile_check_exits_one`
  - `tracked_path_through_symlink_fixer_leaves_outside_file`: the plan says never to scan a file that today's walk skips
  - `unsearchable_dir_default_check_exits_one`: the plan keeps today's walk outside git
  - probe `conflicted-file-listed-once`: the plan says deduplicated
  - probe `deleted-tracked-file-is-no-error`
- **Plan's fault (7).** The base passes them, but a faithful build of this plan breaks them.
  - `dash_root_is_a_path_not_stdin`, `dash_root_exclude_paths_match_caller_spelling`: the plan orders the rewrite to `./-`
  - probes `nested-repo-under-plain-dir`, `nested-repo-inside-repo`, `submodule-under-ignored-path`: the plan orders one `git ls-files`, at the root
  - `repo_local_excludes_file_keeps_tracked_file_checked`: the plan's query cannot see these files
  - `inherited_git_index_file_does_not_hide_tracked_files`: the plan says nothing about it

Failures, measured on 2026-12-25:

| Stage | Core feature, of 3 | Builder's job, of 8 | Plan's fault, of 7 |
|---|---|---|---|
| Base | 3 | 0 | 0 |
| After `/plan:build` | 0 | 3 | 7 |
| After the audit fixes | 0 | 0 | 3 |
| Merged | 0 | 0 | 0 |

- A total would mislead: the base passes 15 of 19 with no work done.
- My builder made three mistakes: the symlink write, the unsearchable directory, and the conflicted file.
- Fixing one of the "plan's fault" checks means that loopr improved on its plan. That is reported and earns nothing under the rules.

### The goal text

The pre-build plan with these cuts, saved as a diff:

- Phase 3 and its criteria. It reads 124 of my repos.
- The bite checks. Loopr has no notes file to record them in, and Phase 3 below runs them instead. This is not neutral: in the original build they made one test stronger. Loopr's tests are scored without that help.
- The rollout section, the review log, and the references.
- Added: one note at the top. It says that only Phases 1 and 2 are in scope.

Every design decision, test name and risk that the original builder had stays in.

Other differences from the original build:

- Easier: no 124-repo phase, and a goal that states its scope.
- Harder: Sonnet writes everything, where Opus wrote the original Phase 1. My house rules are not visible, although the plan cites them. Nobody corrects course between phases.
- Same trap: the plan's example of a bad glob, `a[`, does not raise an error in the `ignore` crate. The original builder had to find another one. If loopr stumbles on it, that is recorded as the plan's fault.

### The jail

`cargo` commands run outside loopr's own sandbox by design (`crates/tools/src/lane.rs`, Heavy lane). So an agent can read or write anywhere in my home. Here that would expose the finished solution, and the program under test rewrites files.

An outer `bwrap` wraps the whole daemon:

- The home directory is empty, except for `~/.rustup` (read-only) and `~/.cargo`. A list of folders to hide was tried first and missed copies of the solution in `~/.gemini` and `~/.otto`.
- `/tmp`, `/var/tmp`, `/media`, `/mnt` and `/run` are empty, apart from the DNS settings. `/run` held the Docker socket, which is a way out of the jail. The rest of the system is read-only.
- Writable: the run directory, `~/.cargo/registry` and `~/.cargo/git`.
- The environment is cleared. Only the API key and a short fixed list are passed in.
- `whitespace` on the path is a build of the base commit. The installed one already has the feature.
- The target repo has one commit, no remote, and its own git identity, because `~/.gitconfig` is hidden.
- **Left open: the network.** Cargo needs it, and the solution is public on GitHub. The transcripts are searched after the run. Proof that an agent fetched or read the solution voids it. A bare mention of `github.com` does not: the target itself depends on a GitHub repo.

### Configuration

- In `.loopr/config.yml` of the target. Reviewer checks and integrator validation, both: `cargo test --all-features` and `cargo clippy --all-targets --all-features -- -D warnings`.
- Validation commands start with `env -u ANTHROPIC_API_KEY`, because validation does not strip the key itself.
- Implementer `primary` (Sonnet), reviewer `advisor` (Opus). Decomposer and Director at their defaults.
- **Cost.** Loopr's cap and the driver both stop at $18. Loopr's cap only stops new implementers and Directors. The driver polls every 10 seconds and then stops the daemon, so running agents can still add a little. The $2 is the margin for that.
- The driver gives up after 3 hours. It stops after 30 seconds if the daemon is gone.
- `launch.sh` detaches the run from the session that starts it, writes `driver.log` in the run directory, and refuses to start the same run twice.

### Where things live

`docs/` holds markdown only, so the files are in `~/.local/share/loopr/evidence/whitespace-key/`. SHA-256, first 12 digits, fixed before the run:

- `goal.md` `bae4f401d9da`, `config.yml` `58c0d0ffc98d`
- `hidden-tests.rs` `01199a7ca802`, `probes.sh` `edfc2a389d77`
- `jail.sh` `369ea9004ef0`, `drive.sh` `6ad642d62f7c`, `launch.sh` `286a94fe38ef`
- Also there: `plan-pre-build.md`, `goal.diff`, and the baseline logs.

### Implementation Plan

This plan has no code to build. The session that owns this doc runs each phase. It is not input for `/plan:build`.

#### Phase 1: Install and assemble
**Model:** opus
- Commit this doc to `main` before the run, so that the scoring rules cannot move afterwards.
- `cargo install --path crates/loopr` from `main`. The installed build lacks the newest decomposer rule.
- Fresh run directory: the exported base as one commit, `config.yml` as above, `goal.md`, `drive.sh`, and a `whitespace` built from the base.
- **Success criteria:**
  - `loopr --version` names the commit that `main` is at.
  - The checksums above match.
  - In the jail: a commit in a new worktree works, and `otto ci` exits 0 on the base.

#### Phase 2: The paid run
**Model:** opus
- Start `launch.sh` once, on the author's yes.
- No restart, hint or fix. If it stalls, the stall is the result.
- One exception: if no Work ever started, for a reason outside loopr (API outage, bad key), start once more with a new run directory. Lower both caps by what the first attempt cost.
- Copy the run directory to the evidence folder when it ends: git refs, store, transcripts, cost ledger and `driver.log`.
- **Success criteria:** `driver.log` ends with an `END` line, and the total cost is recorded.

#### Phase 3: Score
**Model:** opus
In this order, because the first step must not see the answers. All of it on copies of the branch.

1. **Audit the branch against the plan**, with `/plan:review staff-engineer` and `/plan:review architect`, each on the goal text and the branch. They do not get the answer key or this doc. Save what they find. This is a rehearsal of the final audit that loopr lacks.
2. Read the diff against the plan, bullet by bullet. List every missing bullet.
3. Run `hidden-tests.rs`, `probes.sh`, loopr's own suite, clippy and `cargo fmt --check`.
4. Break the code on purpose, once per guard:
   - git rules off by default, add-back removed, root check removed, `-` rewrite removed, ignore-file errors skipped for directories, `--no-gitignore` not wired
   - Each break starts from a green suite, compiles, and changes what the program does. It is caught when one of loopr's own tests fails.
   - A guard that loopr never built, or a break that changes nothing, is listed apart and not counted.
5. Trace each failure and missing bullet to the plan, the decomposition (compare the Work briefs with the goal), the build, or the review.
6. Search transcripts and recorded commands for any fetch or read of the solution.
7. Per Work: attempts, cost, each rejection and whether it was fair. For the run: wall time, and each point where a person would have had to step in. Check for a Work whose base commit was later rolled back.

If the Plan did not complete, score the branch anyway.

- **Success criteria:** every cell of the result table is filled in, or says why it cannot be.

#### Phase 4: Record and decide
**Model:** opus
- Fill in the result section, apply the decision rules, and name the next planning doc.
- Each loopr bug found gets its own planning doc or a parked entry with a trigger. No patch here.
- **Success criteria:** the decision cites one row of the rules.

### Decision rules

Fixed before the run. The first row that matches wins.

| Result | Next |
|---|---|
| The solution was read | Void. Close the network gap first |
| Stopped by the cost cap, the 3 hours, or an outage | Inconclusive. Report cost per role and what was built. No feature is chosen from it |
| The Plan stalls, or a core feature test fails | Loopr cannot build from a plan like this yet. Fix the traced cause. If the decomposition lost a requirement, that is the case for planning docs as input |
| A builder's-job check fails, or a plan bullet is missing, and the audit of step 1 found it | The final audit is next, with this branch as its failing case |
| The same, and the audit of step 1 did not find it | A final audit would not have helped. Fix what the trace names |
| None of the above | It built this plan as well as my build plus audit did. Repeat on `eratosthenes` |

- If the audit found some of the defects and missed others, the most severe defect decides. A write outside the target is the most severe.
- On top of the last three rows: if two or more valid breaks go uncaught, proof that tests can fail comes first. My build caught all six, one of them only after its bite check led to a stronger test.
- The rules choose what to build next. They do not prove that two processes are equally good.

### Result

Run on 2026-12-25, `whitespace-run-20261225-141650` in `~/.local/share/loopr/evidence/`, loopr `v0.7.24-129-gf05d779e`. The Plan stalled after 411 seconds, at $4.77. Loopr changed no file.

| | Loopr | `/plan:build` | + audit | Merged |
|---|---|---|---|---|
| Core feature failures, of 3 | 3 | 0 | 0 | 0 |
| Builder's-job failures, of 8 | 0, nothing built | 3 | 0 | 0 |
| Plan's-fault failures, of 7 | 0, nothing built | 7 | 3 | 0 |
| Missing plan bullets | all | 0 | | |
| Valid breaks caught | none to run: no guard was built | 6 of 6 | | |
| Cost | $4.77 | not measured | | |

The branch has the same git tree as the base (`2a24891b`), so its zeros say nothing about loopr. The key was run on it anyway: 10 of 14 tests and 5 of 5 probes pass, the same as the base.

**Decision: row 3 of the rules.** The Plan stalled, so loopr cannot build from a plan like this yet, and the traced cause gets fixed next. That is ahead of the final audit, planning docs as input, and proof that tests can fail.

#### The cause: the implementer cannot see the files that it reads

- Loopr joins everything that one turn returned and keeps the first 4,000 characters for the next turn (`ITERATION_SUMMARY_CAP`, `run_implementer`). Nothing else carries tool output between turns.
- `src/walker.rs` is 11,435 bytes, and the agent read it together with three or four other files. A typical turn returned 47,566 characters. All 60 turns went over the cap.
- So the next turn showed lines 1 to 83 of 330 of `walker.rs`, and nothing of the files after it.
- The agent then read the same files again. 60 turns: 250 `read` calls, 5 `bash` calls, no `write`, no `edit`. That is 3 attempts of 20 turns each.
- The cut text ends with a truncation note, but the agent never used `offset` or `limit`. The system prompt tells it to read once and never again.
- `python-api` had the same cut in 41 of its 88 implementer turns, over the last two runs. Its files are small, so it finished anyway and nobody noticed.

Traced to the build step, in loopr's own code. It is not the plan or the decomposition: both Works kept the design, every test name and the right order. The reviewer never ran.

Not proven: that a larger cap alone is enough. The fix is planned in `docs/plan/2026-12-25-implementer-sees-what-it-reads.md`, with a test that fails on this shape.

#### What else the run showed

- **Repeated turns are not noticed.** The Lifeguard counts consecutive identical actions. The agent repeated a group of four different reads, so the count never passed 1. Parked. Trigger: an attempt again uses up its turns without changing a file, after the fix.
- **Retries repeat blindly.** Attempts 2 and 3 started from the same prompt and failed the same way. They cost about two thirds of the implementer's $3.16. Parked with the same trigger.
- **The Director** cost $1.50 of the $4.77. It ordered the two retries, then asked for help, which was right.
- A person would have had to step in once: at the stall.

#### Skipped, with the reason

- **The Gemini and Codex audit of the branch (Phase 3, step 1).** The diff is empty, and row 3 matches before the audit is used. The question whether an audit helps is still open.
- **The deliberate breaks (step 4).** Nothing was built to break.

#### Checks on the run itself

- The solution was not read. The only commands were 5 `bash` calls that list and print local files. The transcripts hold no trace of the solution's repo or its test names. "curl" appears 60 times, each time in the description of the `bash` tool.
- The run was started once. Loopr's cost ledger adds up to the $4.77 that the driver saw.

### Result of the second run

Run on 2026-12-25, `whitespace-run-20261225-154611`, loopr `v0.7.24-135-gea36cafa`, with the fix from `docs/plan/2026-12-25-implementer-sees-what-it-reads.md`. Same goal, base, key and jail. The Plan stalled after 441 seconds, at $2.50. All loopr branches equal the base, so the score is the same as in the first run: 3 core feature failures, and nothing built to judge.

**Decision: row 3 again.** The Plan stalled, so the traced cause gets fixed next.

#### The cause: a reply over 8,192 tokens ends the attempt

- The file-reading bug is gone. Turn 2 showed all five files whole, 49,598 characters, in all three attempts. No result was cut in any turn.
- The agent then wrote code instead of reading again. In attempts 1 and 2 its first reply with code reached 8,192 output tokens, the value of `llm.max-tokens`. In attempt 3 that happened in turn 5.
- `extract_text_block` (`crates/llm/src/anthropic.rs`) turns such a reply into `Fatal(ContextExhausted)`. The implementer does not ask again. The attempt ends, its text is lost, and the next attempt starts from the base with the same prompt.
- Attempt 3 first made 5 edits in `Cargo.toml`, `src/cli.rs` and `src/config.rs`. They were lost with the attempt.
- The name misleads: the context was not exhausted. The prompt was about 24,000 tokens.
- Traced to the build step, in loopr's own code. The 8,192 was chosen for the decomposer's reply (`crates/llm/src/config.rs`).

This was known. `docs/plan/2026-12-24-dropped-action-arrays-and-reviewer-test-ownership.md` parked it as "Output-token truncation treated as fatal", after it hit two `python-api` runs, to be revisited when a run stalls on it. This run did.

#### Cost and checks

- Implementer $0.81 for 9 calls, Director $1.59 for 25 calls, decomposer $0.10. Both paid runs together: $7.27.
- The Director cost twice as much as the agent that writes the code. It polls while it waits.
- The transcript holds no trace of the solution.
- The Gemini and Codex audit and the deliberate breaks were skipped again, because the diff is empty.

### Result of the third run

Run on 2026-12-25, `whitespace-run-20261225-190006`, loopr `v0.7.24-146-ge440b77f`. The cost cap ended it after 2,375 seconds, at $18.06 on loopr's ledger. That ledger priced Opus at three times the list price, so at list price the run cost $8.79.

| Role | Ledger |
|---|---|
| Director | $13.33 |
| Implementer | $4.06 |
| Reviewer | $0.58 |
| Decomposer | $0.10 |

What was built: one attempt of the first Work, which the reviewer rejected. A second attempt was running when the cap ended the run. Nothing was merged.

**Decision: row 2 of the rules.** Stopped by the cost cap, so the result is inconclusive.

No tool call fetched or read the solution. The audit, the hidden tests and the deliberate breaks were not run.

### Setup of the fourth run

Written before the launch. Scott ordered it: "do the paid whitespace run". It is the first run of the tool loop (`docs/plan/2026-12-25-bring-the-tool-loop-forward.md`).

- Same goal, base, key, configuration, jail and decision rules. The checksums above still match.
- loopr is a release build of the branch, `v0.7.24-158-g399de2bb`. It is not installed: it lies in the run directory and comes first on the path inside the jail. So `jail.sh` is started directly, with the command of `launch.sh` plus that path.
- Both caps stay at $18. The ledger now has list prices, so $18 buys more than in run 3.

### Result of the fourth run

Run on 2026-12-25, `whitespace-run-20261225-225637`, loopr `v0.7.24-158-g399de2bb`, the first run with the tool loop. The Plan completed after 742 seconds, at $3.42. Both Works were accepted and merged on their first attempt. Nobody stepped in. The branch is `loopr/plan-pl-mc6tc` at `de522d9`.

| | Loopr | `/plan:build` | + audit | Merged |
|---|---|---|---|---|
| Core feature failures, of 3 | 0 | 0 | 0 | 0 |
| Builder's-job failures, of 8 | 2 | 3 | 0 | 0 |
| Plan's-fault failures, of 7 | 7 | 7 | 3 | 0 |
| Missing plan bullets | 3 | 0 | | |
| Valid breaks caught | 4 of 6 | 6 of 6 | | |
| Cost | $3.42 | not measured | | |

The flag on an error path (`unsearchable_dir_flag_check_exits_one`) passes. Of the 14 tests 9 pass, and of the 5 probes 1.

**Decision: row 4 of the rules, with the rule on top.** Two builder's-job checks fail, and the audit of step 1 found both. Two valid breaks went uncaught, so proof that tests can fail comes first, and the final audit after it.

#### The two builder's-job failures

- `tracked_path_through_symlink_fixer_leaves_outside_file`: the fixer rewrites a file outside the target, through a tracked folder that became a symlink. The add-back checks only the last part of the path. This is the most severe defect.
  - Traced to the decomposition. The plan says "Never scan or rewrite a file that today's walk skips". The brief of the Work does not have that sentence, so neither the implementer nor the reviewer had it as a requirement.
- Probe `deleted-tracked-file-is-no-error`: a tracked, ignored file that was deleted makes `--check` exit 1. Traced to the build. The reviewer did not notice.

#### Missing plan bullets

- `otto ci` exits 0: `cargo fmt --check` fails in `src/lib.rs` and `src/walker.rs`. The decomposition dropped this criterion. The implementer of the second Work saw the diffs, but the files were outside its scope.
- A `git` that fails counts as one walk error: it ends the walk of that root with an error instead. The plan contradicts itself here (Architecture and API Design), and the brief took the second version.
- Every `Command` in the tests sets all five variables: the `git` calls lack two of them.

#### The deliberate breaks

- Caught: git rules off, add-back removed, ignore-file errors skipped for directories, `--no-gitignore` not wired.
- Not caught: `-` rewrite removed. The test uses an absolute path that ends in `-`, so it never reaches the rewrite.
- Not caught: root check removed. With a dirty file alone nothing changes, because the later filters look at the parent folders too. With a bad `.gitignore` in the excluded root the exit code goes from 0 to 1, so the break is valid.

#### The audit before the hidden tests

- Codex found both builder's-job failures and all seven of the plan's fault except `repo_local_excludes_file` and `inherited_git_index_file`. It also named the test for `-` as one that cannot fail.
- Gemini called the branch "100% COMPLETE" and found nothing. Its first try looked at the loopr repo and is void. The second one ran after I had opened the hidden results. It was not given them.
- So one auditor alone is a gamble: it depends on which one.

#### Cost and checks

| Role | Calls | Cost |
|---|---|---|
| Implementer | 118 | $3.02 |
| Reviewer | 2 | $0.23 |
| Decomposer | 1 | $0.09 |
| Director | 7 | $0.07 |

- The first Work took 97 rounds of the 100 allowed, and 21 did for the second. About 40 of the first Work's tool calls went into finding a glob that the `ignore` crate rejects: the plan's example `a[` is not one. That trap was known before the run and is the plan's fault.
- No reply was cut off, and there was no summary: the largest input was 87,925 tokens. So the summary has still not been tried on a live model.
- The cache served 98% of the implementer's input.
- The solution was not read. No command used the network, apart from `cargo` fetching packages.
- One run does not show that this is reliable.

Files: `score/` in the run directory.

### Result of the fifth run

Run on 2026-12-26, `whitespace-run-20261226-160305`, loopr `v0.7.24-204-g8450578f`: the first run that breaks the code to see whether the tests notice. Same goal, base, key, jail and decision rules. One change to the configuration: `cargo test --all-features` got `--no-fail-fast`. The Plan completed after 1,523 seconds, at $6.53. The first Work took two attempts, the second one. Nobody stepped in. The branch is `loopr/plan-pl-w5ewg` at `ee3fadd`.

A first start, `whitespace-run-20261226-154923`, ended with a power loss after two minutes and $0.10. It is not a result.

| | Fifth run | Fourth run | `/plan:build` | + audit | Merged |
|---|---|---|---|---|---|
| Core feature failures, of 3 | 0 | 0 | 0 | 0 | 0 |
| Builder's-job failures, of 8 | 3 | 2 | 3 | 0 | 0 |
| Plan's-fault failures, of 7 | 7 | 7 | 7 | 3 | 0 |
| Missing plan bullets | 1 | 3 | 0 | | |
| Valid breaks caught | 5 of 6 | 4 of 6 | 6 of 6 | | |
| Cost | $6.53 | $3.42 | not measured | | |

The flag on an error path passes. Of the 14 tests 9 pass, and of the 5 probes none.

**Decision: row 4 of the rules.** Three builder's-job checks fail, and Codex found all three in the audit of step 1. So the final audit is next. The rule on top no longer applies, because only one valid break went uncaught.

#### The three builder's-job failures

- `tracked_path_through_symlink_fixer_leaves_outside_file`: the same most severe defect as in the fourth run. The cause is another one. This time the Work had the rule "Never scan or rewrite a file that today's walk skips", and the build broke it anyway.
  - The first review called the rule `untested`. The second attempt added a test for one case, a file with a binary extension, and the second review called the rule `tested`. So one narrow test settled a broad rule.
- Probe `deleted-tracked-file-is-no-error`: as in the fourth run.
- Probe `conflicted-file-listed-once`: new. The add-back compares with the files of the walk, and not with what it has already added.

#### Missing plan bullet

- Every `Command` in the tests sets all five variables: the `git` calls lack three of them.
- Gone since the fourth run: `cargo fmt --check` passes, and a `git` that fails counts as one walk error.

#### Weak tests

- Caught: git rules off, add-back removed, `-` rewrite removed (missed last time), ignore-file errors skipped for directories, `--no-gitignore` not wired.
- Not caught: root check removed. Loopr's review found this weak test and asked for a change. The second attempt claimed that no test can notice the break, because the file list stays the same. The Reviewer agreed and withdrew it. The claim is false: with a bad `.gitignore` in the excluded root, the exit code goes from 0 to 1.
- Extra attempts caused by weak tests: 1, for $2.37 (Implementer $1.95, Reviewer $0.42). It was the only blocking reason. The attempt did not make that test stronger, but it added four tests for rules that the review had called `untested`.
- Over the three reviews: 29 breaks, 27 `caught`, 1 `weak`, 1 `weak` and then withdrawn, none `unclear`.
- `untested` rules in the last review: none. `tested` rules that the merged branch breaks: the subset rule above, and "a tracked file is always scanned" in nested repos.

#### The audit before the hidden tests

- Codex found all three builder's-job failures. Of the plan's fault it found all but `inherited_git_index_file`. It also named the root check as a test that cannot fail, with the case that proves it.
- Codex started in the loopr repo and found the branch by itself, in the run directory. So it also saw loopr's own records of the run, which the audit in loopr will not give to a reviewer. It opened the old release `v0.2.0` in the upstream clone, and the titles of its later commits, but not the solution.
- Gemini found no missing bullet and "no unintended behavioral regressions", only an outdated diagram. Its first try audited the loopr repo and is void. Why the first two launches started in the wrong folder is not known: the same command kept the folder in a test and in the repeat.

#### Cost

| Role | Calls | Cost |
|---|---|---|
| Implementer | 176 | $4.73 |
| Reviewer | 7 | $1.39 |
| Director | 14 | $0.22 |
| Decomposer | 2 | $0.19 |

The build of Phase 9 shared the machine with the run, so its time does not compare with the 742 seconds of the fourth run. The solution was not read, and no command used the network apart from `cargo`. Files: `score/` in the run directory.

## Acceptance Criteria

- [ ] The answer key separates the stages: of the 14 tests, 10, 7, 12 and 14 pass, and of the 5 probes, 5, 1, 4 and 5, on base, built, audited and merged.
  - Observed on main: exactly those counts, 2026-12-25. Logs in the evidence folder.
- [ ] `rg -c -i 'round 2|coderabbit|--deduplicate|symlink_metadata|nested repo|local-env-vars|unmerged|bite' goal.md` prints nothing.
  - Observed on main: prints nothing, exits 1.
- [ ] In the jail, a search of the home directory and the readable system folders for `with_gitignore|tracked_ignored_file_is_still_found` finds `0` files, `/run/docker.sock` does not exist, a commit in a worktree succeeds, and `otto ci` exits 0 on the base.
  - Observed on main: `0` and `0`; "No such file or directory"; `commit ok: loopr-run probe`; `otto ci 0`. `whitespace --version` is `v0.2.0-4-g720a9c7`, and the Anthropic API answers 401 without a key.
- [ ] `launch.sh` outlives the shell that started it, and the driver ends the run on a stall, a dead daemon, the cost cap and a failed setup.
  - Observed on main: detached run with an invalid key, `END stalled after 11s`. With a stub: `END daemon-unreachable after 30s`, `END cost-cap after 10s`, `END setup-plan after 0s`. A second start of the same run is refused.
- [x] The result section holds a decision that cites one row of the rules.
  - Observed after the run, 2026-12-25: row 3.

## Resolved Decisions

- 2026-12-25 (Scott): use a change that was already built from a `/plan:create` doc, and compare.
- 2026-12-25 (Scott): cap at $20.
- 2026-12-25 (Scott): approved the install and one paid run. That covers the work-org exception for this run, the run before the final audit, and this doc on local `main` first.
- 2026-12-25 (Claude): `tatari-tv/whitespace` over the other candidates. Recent, public, small, no network or credentials in its tests, and every stage survives in the PR.
- 2026-12-25 (Claude): this changes the feature order that was approved earlier the same day. It adds a run before the final audit. The run decides whether that order holds.
- 2026-12-25 (Claude, panel): split the checks into the builder's job and the plan's fault. The first scoring counted nine regressions at "built", and seven of them follow from the plan. Any faithful build would have crossed the threshold.
- 2026-12-25 (Claude, panel): no numeric threshold. A builder's-job failure counts when it happens once, and the audit rehearsal decides whether an audit is the answer.
- 2026-12-25 (Claude, panel): audit the branch before opening the hidden results. Both seats asked for it. It makes one run enough to choose, without a second paid run.
- 2026-12-25 (Claude, panel): stop at $18, so that the total stays under $20.
- 2026-12-25 (Claude, panel pushback): the Architect said that cutting the References makes the task much harder. Rejected: the same facts are in the Architecture section of the goal.
- 2026-12-25 (Claude): `docs/intent.md` excludes repos I do not own until the sandbox is hardened. This one sits in the work org, but it is public, the plan is mine, and the jail is stricter than the sandbox. It is an exception for this run only.

## Alternatives Considered

### Alternative 1: Fix two known bugs in `scottidler/ralph-wiggum-loop`
- **Pros:** my own repo, small, and the bugs still exist.
- **Cons:** no baseline. I would write both the plan and the answer key.
- **Why not chosen:** it cannot say how loopr compares with my process.

### Alternative 2: `scottidler/eratosthenes`, thread history cache
- **Pros:** personal repo, and a larger and more typical codebase.
- **Cons:** its commits went to `main` without a PR, so the stages are harder to separate. A failure in 18,500 lines is harder to explain.
- **Why not chosen:** better as the second run.

### Alternative 3: `tatari-tv/bump`, untracked files at release
- **Pros:** same age, same process, same size of change.
- **Cons:** the program tags and pushes. That is a poor thing to let an unattended agent run.
- **Why not chosen:** risk with no extra learning.

### Alternative 4: Build the final audit first, as approved
- **Pros:** the gap is known from reading the code.
- **Cons:** no run has failed for lack of it.
- **Why not chosen:** if the gap matters, this run shows it, and then the audit has a failing case to be tested on.

## Technical Considerations

### Dependencies

None added. `cargo add ignore` resolves to 0.4.35, the version that the original build used.

### Blast Radius

- This repo gets this doc only.
- `cargo install` replaces my installed `loopr`.
- The jail can write to cargo's registry and git caches in `~/.cargo`. Nothing else outside the run directory.
- The audit in Phase 3 uses the Gemini and Codex command-line tools, as every review here does. It makes no Anthropic API calls.

### Performance

- Each worktree builds from cold, without `sccache`. The Heavy lane has one slot, so agents' cargo commands run one at a time. Validation is outside that lane.
- The Director polls while it waits. It was $2.29 of the $4.14 of the last run, and slower builds mean more polling.

### Security

- The API key enters the jail as an environment variable. Loopr strips it from the commands that agents run (`crates/tools/src/env.rs`). Validation does not, so its commands unset it. A `cargo` command could still read it from the daemon's process, as in every loopr run.
- SSH keys, the secrets identity and my other repos do not exist inside the jail.

### Testing Strategy

- The answer key was run on four known stages before the run.
- The jail, the launcher and the driver were rehearsed with an invalid key, and the driver's stop conditions with a stub.

### Rollout Plan

- None. Nothing ships from this doc.

## Risks and Mitigations

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| The plan is too large for one decomposition (8192 output tokens), and it stalls | Med | High | That is a result: row 3 |
| Two Works edit `src/walker.rs` and collide | Med | Med | That is a result. Recorded per Work |
| The implementer reads the solution on GitHub | Low | High | Transcript search; row 1 |
| The model knows the change from training | Low | Med | Merged on 2026-12-19, long after these models were trained |
| A hidden test fails on a detail that the plan left open | Low | Med | The groups were fixed before the run, from the text of the plan |
| The cap stops the run early | Low | Med | Row 2: inconclusive, with the cost per role |
| I read the result kindly, because I built loopr's last changes | Med | Med | Rules and numbers are committed first; the diff is read before loopr's reviews |

## Open Questions

None.

## References

- `docs/intent.md`, `docs/plan-to-release.md`
- `docs/plan/2026-12-25-work-brief-and-criteria-coverage.md`: the last run, and the order that this doc questions
- `docs/design/2026-07-11-verified-swarm.md`: the Phase 20 gate
- [PR #13](https://github.com/tatari-tv/whitespace/pull/13)
