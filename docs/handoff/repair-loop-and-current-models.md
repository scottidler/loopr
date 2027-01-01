# Handoff: run the whole repair loop with paid models

Branch: main

Written 2026-12-28, updated 2026-12-31. All 11 phases are built, the audit is finished, and the branch `current-models-and-prices` is merged into `main`.

Scott's order (2026-12-28): "finish the audit, then run the whole loop with paid models".

## Next action

**Scott answers the question about the `riki` plan.** Steps 1 and 2 below are done: the audit is finished, and the paid loop passed on 2026-12-31 with v0.7.26. The result is in the planning doc, under "The whole repair loop with paid models". The question is in `loopr show pl-v5yd7`, in `~/.local/share/loopr/evidence/riki-loop-20261231`. After the answer, change the `riki` plan and run it as a new Plan.

## Read first, in this order

1. `docs/plan/2026-12-27-current-models-and-repairs.md`: the summary, "Part 2: The Director after a failed repair" in the Proposed Solution, Phase 10 with its results, and "Implementation audit" in the Resolved Decisions.
2. `docs/plan/2026-12-27-current-models-and-repairs-implementation-notes.md`: the last two sections.
3. `~/.cache/review-panel/runs/b6afc703/synthesis.md` (the panel's audit), `~/.cache/review-panel/runs/31c7a458/staff-engineer.md` (Codex on Phases 7 to 9) and `~/.cache/review-panel/runs/e3c4eafb/staff-engineer.md` (Codex on Phases 1 to 4).
4. `crates/loopr/CLAUDE.md`, "The final audit".

## State

- Released and installed as v0.7.26. The config in `dotfiles` names the 5.6 models.
- What landed:
  - Part 1, the 5.6 models: `01a43a2f`, `833147e8`, `9d9c5abb`, `5f8509dd`
  - Part 2, the Director after a failed repair: `7648d503`, `6633ab3c`, `2006f537`
  - The live test: `5424b219` (rules and test), `1272bd70` (results)
  - Marked as implemented: `0cf2d807`
  - Fixes from the audit: `fa47700b` (every role needs a price), `85c36ee5` (six defects in the repair loop), `9eeedea2`, `1f36a743` and `1529a186` (what Codex found in Phases 1 to 4)
- `otto ci` was green on the content of `1529a186`. All nine acceptance criteria passed at `1272bd70`.
- What the measurements say:
  - Tests written before a repair failed their trial (0 of 5 for `riki`), and Scott dropped them.
  - The Director names the cause, on one case.
  - Its words made no measurable difference: 5 of 5 repairs held with its answer, and 5 of 5 without.

## Step 1: finish the audit (done)

- Codex reviewed Phases 1 to 4 on 2026-12-31. Five defects are fixed, and one sentence of the plan is corrected. See "Implementation audit" in the doc.

## Step 2: the whole loop with paid models

**What is not proven:** no paid run has gone from a failed repair through the question to the Director, the next repair, its review and the next audit. Phase 10 ran the question and the repair each alone.

**The case that I suggest:** the stalled Plan `pl-v5yd7` of `~/.local/share/loopr/evidence/riki-run-5-6-20261228`. It was built with the 5.6 models. Its first repair was merged, and audit 2 blocks it with findings 4, 5 and 6. With the new loopr, a revival has to lead to the question by itself. The audits have cost $2.35 of `audit.max-cost-usd` ($10), and one of three repairs is used.

1. Copy that whole folder to a new one, for example `riki-loop-<date>`. It is 2.9 GB. Never write into the original: it is the evidence of Phase 5.
2. Put a release build of `main` into `bin/loopr` of the copy, and its commit into `bin/built-from.txt`.
3. Take `resume.sh` and `start-resume.sh` from `~/.local/share/loopr/evidence/riki-run-20261227`. They revive a stalled Plan in the jail and wait. Change in them:
   - the id of the Plan: `pl-rympv` -> `pl-v5yd7`
   - the limits: they say $6.50 and 9,000 seconds. Use a cap of $19 and `per-run-cost-usd` of 20, as `drive.sh` and `start.sh` of the 5.6 run do
4. Rehearse for free, without the key: the config loads, the six roles resolve to the 5.6 models, and the binary is the new one.
5. **Write the pass rules into the doc and commit them before the first paid call.** In Phase 6 that order was broken. Mine would be:
   - The question is asked once, and its answer is in `loopr show`.
   - After a `repair`: the order has the cause and the guidance, the Reviewer accepts it or loopr gives it up, and the next audit runs or the Director is asked again.
   - No question is paid for twice. No call ends with a 400. The run ends as `complete` or `stalled` with a reason that is true.
   - Whether the repair holds is recorded and does not decide. It is one case.
   - When the first answer is `design` or `give-up`, the loop has not been shown. Say so, and do not count it as a pass.
6. Run it once. Record the numbers in the doc, whichever way it went, and correct the sentence in the summary of Part 2 that says no paid run has done this.

- Approval: paid runs up to $20 of recorded cost each are pre-approved in `CLAUDE.md`, rule 6. The doc needs an `Approved by author: standing approval in CLAUDE.md, <the run> (YYYY-MM-DD)` line.
- A bug found in the run gets written into a planning doc before a fix (`docs/intent.md`).

## Then

- End with the handoff block of `plan:build` ("The handoff block" in its `orchestrating.md`). It needs `plan-bite status --final` with exit 0.
- Do not tag, release or install. Scott decides that.
- After a merge and a release, `~/.config/loopr/loopr.yml` changes in `dotfiles`, not before. "Operator steps, after the merge" in the doc has the steps.

## Left as it is

- The cost of a call that a time limit or a shutdown cuts off is not saved. The calls of the audit have the same limit.
- `docs/vision.md` has old model ids in its example of `models:`. That was so before this branch.
- The branch `loopr/plan-pl-rympv` in `riki-run-20261227/target` (`8c5ea70`) and its Plan stay untouched without Scott's word.

## Traps

- A hook refuses a whole Bash command that has an em-dash in it.
- The futures of the audit and of the Director are near the stack limit of a worker thread. Box new calls on that path.
- A test that waits for `Blocked` on a repair can miss it: loopr gives up a repair that asks for help at once.
- `ANTHROPIC_API_KEY` is not set in an agent's shell. The start scripts decrypt it for their own process. Never print it.

## Valid only for a while

- No daemon, agent or background job of mine is running.
- The Codex login lasts until about 2027-01-06. `codex login status` shows only that it exists.

## Suggested skills

- `handoff` in resume mode
- `plan:build` only for its closing rules: all phases are built
- `claude-api` when a finding is about how the API behaves
