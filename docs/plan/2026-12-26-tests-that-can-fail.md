# Planning Doc: Tests that can fail

**Author:** Scott A. Idler (drafted with Claude)
**Date:** 2026-12-26
**Status:** Superseded by `docs/plan/2026-12-26-plan-to-trusted-branch.md`
**Review Passes Completed:** 5/5 (+ one panel round, all findings dispositioned)
**Crates touched:** agents, domain, decomposer, context, ipc, loopr

## Summary

A green test proves nothing when it stays green with the code broken. After the reviewer accepts a Work, it names one small break per new test, and one per goal and non-goal of the plan. Loopr applies each break, runs the configured checks, and turns the accept into `change_requested` when everything stays green. A goal without a test is recorded and passed on, and does not block.

## Problem Statement

### Background

- An accept needs evidence: every criterion cites a run that exists and exited 0. Nothing checks that the run could have failed (`crates/agents/src/reviewer/citation.rs`).
- In the fourth `whitespace` run, 2 of 6 deliberate breaks went unnoticed (`docs/plan/2026-12-25-whitespace-comparison-run.md`). Its decision rules put this doc next.
- A mutation check was parked because no rule said what to break, and any broken file turns a build red (`docs/plan/2026-12-25-rejected-work-carry-and-criterion-evidence.md`). It is a prerequisite of the Phase 20 gate.

### Problem

- `dash_root_is_a_path_not_stdin` and `excluded_root_yields_nothing` pass with the code they are named after removed. Loopr merged both.
- No goal or non-goal of the plan needs a test. In the same run nothing tests that `.ignore` files are not read, though the plan says so.

### What I measured

On both Works of the fourth run, with the messages their reviewer got. 30 paid calls, $4.68. Replies, scripts and scores: `~/.local/share/loopr/evidence/weak-tests-20261226/`.

**One break per new test, first Work.** Five tries by Opus as the reviewer, five by Sonnet as the author, 9 tests each, 90 breaks:

| Outcome | Breaks | What it was |
|---|---|---|
| The named test fails | 55 | the six good tests, five when Sonnet chose |
| All tests stay green | 28 | three weak tests |
| Other tests fail, the named one does not | 5 | Sonnet broke code that the test never reaches, each time for the same good test |
| Does not compile | 2 | Opus |

- Both roles found both known weak tests. The only misses are the two breaks that did not compile.
- Both found a third one that nobody knew of. `non_git_dir_scans_everything` has no `.gitignore` in its folder, so it cannot fail when git's rules apply outside a repo. 9 of 10 edits show that. The tenth only changed comments.
- `clippy`, the run's other check, stayed green on all 28 too.
- Role and model changed together, so this does not compare roles.

**Second Work, which adds only tests.** Three tries by Opus, with the source of the first Work added to the message, 7 tests, 21 breaks: 15 caught, 4 all green, 2 other. One of three first replies was not valid JSON.

- `non_git_dir_check_exits_one` is weak too, 3 of 3 times.
- One good test was blamed, by an edit that belongs to another behaviour. That edit still shows a gap: no test notices that untracked dotfiles are skipped.
- So 1 of 111 breaks blamed the wrong test. One repo, one language.

**Asking the reviewer to confirm an all-green break.** It withdrew 6 of 8 true finds for two weak tests, because "the test does not exercise this code path". That is what makes them weak. So there is no such question before the implementer had a try.

**One entry per goal and non-goal.** Five tries by Opus, 9 rules:

- Two non-goals have no test, 5 of 5 times: `.ignore` files are not read, and a named root that git ignores is still walked. Both are true.
- Four of nine rules got different outcomes from try to try. If they blocked, the same input would have given 4, 3, 4, 6 and 4 findings.
- Line 38, "Never scan or rewrite a file that today's walk skips", was called tested 5 of 5 times. In 4 of them the test turned out weak, in 1 the break did not hit it. **Nobody named the symlinked folder.**

**Tests that try to violate a rule.** Five tries, six tests each: 0 of 30 found the symlink write. Six failed: three were wrong tests, three showed that a repo's own `core.excludesFile` is not read, which was known.

### What this does not do

**It would not have caught the symlink write.** A break shows that a test is weak. It cannot show that code is missing. The final audit of the merged branch is the next step for that.

### Goals

- A test that stays green with its behaviour removed sends the Work back. Where it does not (withdrawn, or first seen in the last attempt), the accept says so.
- For every goal and non-goal of the plan I can see which test protects it, or that none does.
- The implementer gets the exact edit that its test missed.
- I can see every break and its outcome. An accept says how many are unclear or withdrawn.

### Non-Goals

Excluded:

- Finding missing code. See above.
- Tests that the Bundle did not add. A weak old test is not this Work's job.
- Proof without `check-commands`. With none configured nothing runs, and the Review says so.
- Coverage numbers, or generated mutants for a whole file.

Parked:

- **Breaks chosen by the implementer before it proposes.** Trigger: weak tests cost more than one extra attempt per Plan in the next two runs.
- **Goals and non-goals that block.** Trigger: the fifth `whitespace` run merges a branch that breaks one which was recorded as `untested`.
- **Decisions of the plan as rules.** Trigger: a broken decision in a merged branch that a test would have shown.

## Proposed Solution

### Overview

```text
checks green -> reviewer accepts, citations hold
  -> reviewer names breaks (one more call)
  -> loopr applies one break, runs the checks, puts the file back, next one
  -> all green: weak test      -> change_requested, with the edit
  -> goal without a test       -> recorded, and a warning for the next attempt
  -> otherwise the accept stands
```

- The step can only turn an accept into `change_requested`. It never makes one.
- It does not run for a Bundle without a commit, without `check-commands`, or with neither new tests, rules nor entries of an earlier review. The Review says which.
- A reply that cannot be read is asked for again within `max-requeries`. When none is usable, the review fails like today on a malformed verdict. An accept is never saved without the step.

### Who names the breaks

The reviewer, and not the implementer as first proposed:

- A forced proposal has no breaks of the author.
- An author whose break stayed green can fix the test, or pick a break that any test catches. For both known weak tests such a break exists. The reviewer gets no second choice.
- It costs one call, two when something has to be asked again. The implementer would need more rounds, and the first Work of the fourth run used 97 of 100.

### The request (`agents/reviewer/breaks.pmt`)

- The same message as the review, plus the list of new tests and the list of rules. The model is the reviewer's.
- When the Bundle changes no source file, the message also has the source files of the Plan's Works that are done, from the Bundle's commit, up to `diff-byte-cap`. A file that does not fit is named.
- Per new test: `test`, `behaviour`, `file`, `old`, `new`.
- Per rule: `rule`, a `status`, and for `tested` the same fields.
  - `tested`: this test protects it, and this break proves it.
  - `untested`: the input that would go unnoticed, and what a test has to check.
  - `not_testable`: why no test of this Work can show it.
- The text that worked in the measurement stays word for word. Its two important lines: take the behaviour from the Brief and the name of the test, not from its body. Break that one behaviour and leave the others working.

### New tests

- Loopr compares the files of the base commit and of the Bundle's commit, not the diff in the prompt, which can be cut: Rust, Python, Go, JavaScript and TypeScript, with the patterns of `plan-bite`.
- Per file it takes the tests that the new version has and the old one has not, so a moved test is not new.
- A test without a break is asked for once more. In other languages the reviewer's own list counts, and the Review says that it was not checked.

### Applying a break (`agents/src/reviewer/breaks.rs`)

- In the checkout where the checks just passed. It has the dependencies and the build cache, and its green checks are the baseline.
- Not in a copy: a copied Python environment with an editable install still tests the original. I tried it, and a broken copy stays green.
- Before the first break, `HEAD` must be the Bundle's commit. Loopr hashes the tracked files then, and again after the last break. On a difference the step stops, the result does not count, and the Work is blocked with that reason, as for a check that could not run.
- `file` is a tracked, regular file of the Bundle's commit, inside the repo, not under `.loopr/`, and not a test file. A Work that adds only tests breaks code of other Works, so the Work's own file list does not limit this.
- `old` stands in the file exactly once, outside a Rust `#[cfg(test)]` module. An edit that changes only comments or white space is refused.
- Before the write, loopr stores the original bytes beside the checkout. It writes them back after the run, and also when the task is dropped: on shutdown a reviewer gets 30 seconds. After a kill, the next review finds the stored bytes and restores them before anything else.
- The changed file gets a newer time stamp each way, a full second apart. Otherwise cargo and Python reuse the old build.

### Outcomes

| Outcome | When | Effect |
|---|---|---|
| `caught` | A check exits nonzero, and the test's name stands on a line with a failure word | none |
| `weak` | Every check exits 0 | `change_requested` |
| `unclear` | Anything else: no compile, only other tests fail, time limit, `old` not found | asked for once more with the output, then stored |

- `weak` needs no parser, because it only reads exit codes. That matters: it is the one outcome that blocks.
- A new test that never runs is `weak` as well, and should be. It protects nothing.
- `unclear` does not block. It is the reviewer's mistake, and the implementer cannot fix that. The summary of the accept says so: "accepted, 2 of 9 breaks unclear".
- The first `weak` is final. The reviewer cannot swap it for an easier break.

### Rules

- A rule is a numbered item of the plan under a heading or lead-in for goals or non-goals. The decomposer already recognises those (`owners.rs`). A search for words such as "never" was right for 3 of 9 hits, so there is none.
- `Work` gets a field `rules`: number, text and heading.
- **No rule blocks.** The answers change too much from try to try, and a rule can ask for a test in a file that the Work may not write.
- When a weak test sends the Work back anyway, its `untested` rules go along as warnings: "add a test if one of your files can hold it".

### The next attempt

- The issue quotes the behaviour, the edit as a diff, and the sentence "All checks pass with this edit". The next prompt shows 20 issues, weak tests first. When there are more, the last one says how many, and the next review runs those breaks again.
- The retry starts from the rejected work, as today.
- The next review first loads the entries of the Work's last review that has any, and runs their breaks again. It asks for new ones only for new tests and for breaks that no longer fit. So the demands do not change from review to review.
- A weak test that was deleted or renamed does not drop out. Its behaviour goes back into the request, and needs a test with a break.
- A break that is still green on a later Bundle can be one that no test can catch, because the code it removes does nothing. Now the reviewer sees the implementer's claims and may withdraw it, with a stored reason. The accept names it. A review repeated after a crash is not a later Bundle.
- In the last attempt that `max-work-attempts` allows, a break that is green for the first time is stored and named in the accept, and does not block. Nobody could answer it any more, and it can be the reviewer's mistake.

### Records

- `Review.breaks`: per entry the test or rule, behaviour, file, old, new, outcome, the checks' exit codes and an output tail.
- The runs are not `CheckRun` records. `decide_accept` reads a nonzero one as a failure, and here it is the wanted result.
- `loopr show <bundle-id>` returns only the Bundle today. It gets the last Review with it. The Bundle's `summary.md` lists the outcomes. The trace gets one `break` line per run.

### Limits

- `breaks-max` (default 40) and `breaks-timeout-secs` for all of them (default 1800), under `reviewer`. What did not run is `unclear`, and the Review names the limit.
- The call counts against the cost caps like every other one.

### Implementation Plan

#### Phase 1: Apply a break and read the result
**Model:** opus
- `reviewer/breaks.rs`: the checks on a break, apply, run, restore, leftover, the three outcomes. Not wired.
- **Success criteria:**
  - One test per refused break, a comment-only edit included, and one per way to be `unclear`. A build that fails is never `weak`.
  - Every file has its old bytes after every outcome, a time limit and an error of the runner included. A leftover of a killed run is restored.
  - A dropped task leaves the old bytes. A changed `HEAD` stops the step.
  - The recorded replies of one reviewer and one author, as fixtures on the recorded code, give the outcomes of the measurement.

#### Phase 2: Ask for the breaks
**Model:** opus
- `breaks.pmt`, the tool schema, new tests from both commits, the source for a Work that adds only tests, the second request, `Review.breaks`.
- **Success criteria:**
  - A new test without a break is asked for again. For each of the four language patterns one test finds a new test, and one ignores a moved line.
  - A reply that is not valid JSON is asked for again.
  - A test-only Bundle gets the source of the done Works, and an oversized file is named.
  - An old Review without the field loads.

#### Phase 3: Turn a weak test into a change request
**Model:** opus
- The step in `run_reviewer` after the accept, the issue, the stored breaks in the next review, the withdrawal.
- **Success criteria:**
  - A daemon test `weak_tests` with a scripted reviewer: an accepted Bundle with a weak test becomes `change_requested`, the edit is in the next implementer prompt, and the fixed test is accepted.
  - Deleting the weak test is not accepted. A break withdrawn on the second green is stored with its reason, and one on the first green is not possible.
  - A break that is green for the first time in the last attempt does not block, and the accept names it.
  - Without check commands nothing runs, the accept stands, and the Review says why.

#### Phase 4: Rules
**Model:** opus
- `Work.rules` from the decomposer, the rules in the request, the three statuses.
- **Success criteria:**
  - On the fixture of the fourth run the rules are lines 36 to 39 and 43 to 48, and nothing else.
  - An `untested` rule alone leaves the accept alone. With a weak test it is a warning in the next prompt. An old Work without the field loads.

#### Phase 5: Show it
**Model:** sonnet
- `loopr show` with the Review over `ipc`, `summary.md`, the trace, the two config keys with the template of `loopr init`, the CLAUDE.md of each crate, and the entry in `docs/design/2026-07-11-verified-swarm.md`.
- **Success criteria:** a review with one break per outcome shows all three in `summary.md`, with the edit of the weak one.

#### Phase 6: The live test
**Model:** opus
- `crates/agents/tests/live_reviewer_breaks.rs`, ignored by default: both Works of the fourth run through `run_reviewer`, three times each. The checks run with `--no-fail-fast`: without it cargo stops at the first failing binary, and `tests/gitignore.rs` never runs.
- **Success criteria:** an offline twin runs in `otto ci` with scripted replies, and fails when its judge is broken on purpose.

### After the build

Paid steps, not build phases.

#### Operator step 1: the live test
- Approved by author: standing approval in CLAUDE.md, six paid reviews with breaks (2026-12-26)
- Pass, first Work: the two known weak tests are `weak` in at least two of three reviews, and at most one test outside the three weak ones is `weak` in all three together.
- Pass, second Work: `non_git_dir_check_exits_one` is `weak` in at least two of three reviews, and at most two of its seven tests are `unclear` in each.

#### Operator step 2: a fifth `whitespace` run
- Approved by author: standing approval in CLAUDE.md, one paid `whitespace` run, capped at $20 (2026-12-26)
- As in `docs/plan/2026-12-25-whitespace-comparison-run.md`, Phases 1 to 4: same goal, key and rules. One change to the fixed configuration: `cargo test --all-features` gets `--no-fail-fast`. It changes no exit code, only which failures are printed. The six deliberate breaks stay out of every prompt.
- Reported: breaks caught of 6 (last time 4), extra attempts caused by weak tests, their cost, withdrawn and unclear breaks, and `untested` rules that the merged branch breaks.

## Acceptance Criteria

- [ ] `cargo test -p agents breaks` passes with at least 15 tests.
  - Observed on main: `cargo test -p agents breaks` runs 0 tests, 2026-12-26. Phases 1 to 3 add them.
- [ ] `cargo test -p loopr --test weak_tests` passes.
  - Observed on main: `cargo test -p loopr --test weak_tests` finds no such test target, 2026-12-26. Phase 3 adds it.
- [ ] `rg -c 'breaks' crates/domain/src/review.rs` prints at least 1.
  - Observed on main: `rg -c 'breaks' crates/domain/src/review.rs` prints nothing and exits 1, 2026-12-26. Phase 2 adds the field.
- [ ] Operator step 1 passes.
  - Observed on main: cannot run, `cargo test -p agents --test live_reviewer_breaks` finds no such test target, 2026-12-26. Phase 6 adds it.
- [ ] The result of operator step 2 is in this doc, whichever way it went.
  - Observed on main: cannot run before Phases 1 to 5 are built and installed. The last run caught 4 of 6.

## Resolved Decisions

- 2026-12-26 (Scott): write this plan.
- 2026-12-26 (Claude): the reviewer names the breaks. The proposal to Scott said the implementer. The flaw: the author can answer a green break with an easier one, and a forced proposal has none. Both seats of the panel agree.
- 2026-12-26 (Claude): all goals and non-goals instead of "never" rules only. The headings are exact, the word search is not.
- 2026-12-26 (Claude): the plan makes no claim about the symlink write. Two of the measurements looked for it and did not find it.
- 2026-12-26 (Claude, panel): goals and non-goals are recorded and do not block. Both seats asked for that. The proposal to Scott said that each needs a test.
- 2026-12-26 (Claude, panel): in the text: refuse edits without effect, the source for test-only Works, `--no-fail-fast`, the check on `HEAD`, stored entries before the decision to skip, the last attempt, the count in the accept, and the corrected numbers.
- 2026-12-26 (Claude, panel pushback): no confirmation before `weak` blocks. Measured: it withdraws true finds.
- 2026-12-26 (Claude, panel pushback): no copy of the checkout. Measured: a copied Python environment tests the original.
- 2026-12-26 (Claude, panel pushback): the named test need not show as passed for `weak`. `pytest -q` does not print it, and a test that never runs protects nothing.
- 2026-12-26 (Claude, panel pushback): the approval of the paid steps is working rule 6 in the `CLAUDE.md` of this repo, from Scott on 2026-12-25. The panel had an older copy.
- 2026-12-26 (Claude, panel): not done: queue times per break, and a downgrade procedure for the store.

## Alternatives Considered

### Alternative 1: The implementer names the breaks (`plan-bite`)
- **Pros:** weak tests are fixed before the review, without an extra attempt.
- **Cons:** the author can pass with easy breaks. More rounds. A forced proposal has no breaks.
- **Why not chosen:** the choice belongs to someone who does not profit from it. Parked, with a trigger.

### Alternative 2: Generated mutants (`cargo mutants`)
- **Pros:** independent, no model call. 47 mutants in 19 s on this code.
- **Cons:** Rust only. It found neither of the two known weak tests, because its mutants break more than the one behaviour.
- **Why not chosen:** it misses the case this doc is about.

### Alternative 3: The reviewer writes tests that try to break a rule
- **Pros:** could show missing code, with an exit code as proof.
- **Cons:** 0 of 30 found the symlink write, and 3 of 30 were wrong. Three did find a known limit of the `ignore` crate.
- **Why not chosen:** measured, and it does not work yet.

### Alternative 4: A clean checkout for the breaks
- **Pros:** the checkout of the Bundle stays untouched.
- **Cons:** it lacks untracked dependencies such as `node_modules`, and needs its own baseline and build.
- **Why not chosen:** a check that is red for lack of dependencies proves nothing.

### Alternative 5: A copy of the checkout with its dependencies
- **Pros:** nothing to restore. Copying 493 MB took 0.13 s.
- **Cons:** paths inside it can lead back to the original. With an editable Python install every test stays green, so every test would be `weak`.
- **Why not chosen:** it fails in the one outcome that blocks.

## Technical Considerations

### Dependencies

None added.

### Blast Radius

- **This repo only.** Targets need nothing new. The prompt has a new name, so no old copy can hide it.
- **Store:** `Review` and `Work` get one field each, with defaults. An older loopr cannot read rows that have them.

### Performance

- One more model call per accepted review, about $0.16 for the tests of the first Work of the fourth run and $0.18 for its rules, less in one call.
- Each break runs all check commands. On that code one run takes 0.4 s after the first build. A repo with a slow suite pays per break. The time limit bounds it.
- Breaks use the lane for heavy commands, which has one slot. Other Works wait.

### Security

- A break is code from a model that loopr runs without a sandbox. The implementer's own tests already do that, so this adds no new reach. The environment is scrubbed as for every check.
- A break never reaches a commit: it exists only in the checkout, between two writes. The retry and the merge take the Bundle's branch, never uncommitted files.
- The Bundle's text reaches the request, as it reaches the review. It can talk the reviewer into an easy break, and not into an accept.

### Testing Strategy

- As in the phases. No test in `otto ci` calls the paid API.

### Rollout Plan

- One branch, merged after the audit. Then install, operator steps 1 and 2.

## Risks and Mitigations

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| Many first Bundles are sent back once | High | Med | All findings arrive in one review. Step 2 reports the cost |
| A good test is called weak | Low | Med | 1 of 111 measured. Edits without effect are refused, and the reviewer can withdraw it after the implementer's try |
| The reviewer withdraws a true find on the second green | Med | Med | The accept names it, with the reason |
| The Plan stalls on a break that no test can catch | Low | High | Withdrawal, and the rule for the last attempt |
| A flaky suite makes a weak test look caught | Low | Low | The outcome needs the test's own name |
| A linter fails on a break, so a weak test counts as `unclear` | Med | Low | Visible in the count. If it happens often, name the test commands in the config |
| A slow suite blocks the lane | Med | Med | `breaks-max` and `breaks-timeout-secs` |
| `cargo test` stops at the first failing binary, and the named test never runs | Med | Low | `unclear`, not `weak`, and the accept counts it. The config template says `--no-fail-fast` |

## Open Questions

None.

## References

- `docs/intent.md`
- `docs/plan/2026-12-25-whitespace-comparison-run.md`, "Result of the fourth run"
- `docs/plan/2026-12-25-every-plan-item-gets-an-owner.md`, operator step 2
- `docs/plan/2026-12-25-rejected-work-carry-and-criterion-evidence.md`
- `plan-bite` in the `plan` plugin of `tatari-tv/tatari-skills`
