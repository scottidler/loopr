# Handoff: the Director sees why attempts failed, and directs the next one

Branch: main

**Replaced on 2026-12-26:** Scott asked for ONE plan with everything that was suggested, not a doc for the Director alone. It is `docs/plan/2026-12-26-plan-to-trusted-branch.md`. Ignore "Next action" and "Order after this" below.

Written 2026-12-26. Nothing of the Director change is built, and it has no planning doc yet.

## Next action

Write ONE planning doc with `/plan:create`: `docs/plan/<date>-director-directs-retries.md`. Scott agreed to the content below on 2026-12-26. Stop at the handoff block of `/plan:create`; Scott says "build".

The weak-tests doc is a different, finished doc. Do not write it again: `docs/plan/2026-12-26-tests-that-can-fail.md`, 5/5 passes, one panel round, 0 open, `plan-gate check` exits 0. It is untracked, and it is built BEFORE the Director change. `/plan:build` needs it committed first.

## Read first, in this order

1. `docs/intent.md`: each attempt starts from a fresh context, Rust enforces, a judgment space gets narrower and not wider.
2. `docs/plan/2026-12-26-tests-that-can-fail.md`, "The next attempt" and "Records": the new doc builds on `Review.breaks` and the rule for the last attempt.
3. `crates/context/prompts/agents/director/user.pmt` and `system.pmt`: what the Director sees and may do.
4. `crates/agents/src/director.rs`: `build_director_state`, `DirectorAction`. `crates/agents/src/director/skip.rs`: which passes make no call.
5. `crates/loopr/src/daemon/context/spawner.rs`: `override_work`. `crates/loopr/src/daemon/context/retry.rs`: what a retry starts from.
6. `crates/context/prompts/agents/implementer/rules.pmt`, "Work carried from a prior attempt" and the text on untrusted data.

## What is wrong today (read in the code at `7d498b9e`)

- The Director sees per Work the id, title, status and attempt count, and per Bundle the status. Only a `Reviewed` Bundle has evidence with it.
- `user.pmt` has a "Blocked" section, but `build_director_state` always sets `blocked_reason: None`. Probe: `rg -n 'blocked_reason' crates/agents/src/director.rs crates/context/src`.
- The `reason` of `override_work` goes to the daemon log only. No prompt gets it.
- The Implementer gets the newest Bundle's latest review (up to 20 issues), or the reason of an unfinished attempt, and its earlier code. It does not see older rejections, and it is not told where any log is.
- So the Director can say "again" or "give up", and nothing else.

## What the doc must cover (agreed with Scott)

1. **Show it the failures.** For a Blocked Work: every earlier rejection, why each attempt ended, and what changed between the attempts.
2. **Let it direct.** Its guidance goes into the next Implementer's prompt. It ranks below the plan, the Brief and the criteria, and cannot loosen them.
3. **Better choices.** Continue from the earlier code, start clean, or stop early and tell Scott why. A third attempt that fails for the same reason is wasted money.
4. **No whole conversation logs in its prompt.** A summary, plus a way to open one attempt's log when the summary is not enough, and only while a Work is Blocked. Reason: 97 rounds in one Work of the fourth `whitespace` run, and about 145 Director calls in one earlier run (`whitespace-run-20261225-190006`).

Not amended by anyone but Scott: the plan itself.

## Questions the research has to answer

- Does the Director have any tools today, or only a reply of JSON actions? "Open one log" needs one or the other.
- Guidance is model text in another model's prompt. Rejection reasons count as untrusted data there. Which standing does guidance get, and who checks that it does not contradict the plan?
- Where is guidance stored, so that it survives a restart and shows in `loopr show`?
- Does a changed state (the reasons) still let `skip.rs` skip idle passes?
- Is a sharper prompt enough, or should the same failure twice be recognised in code?
- Would showing the Implementer all earlier rejections do most of this without the Director? Measure it before the design relies on the Director's judgment.

## Evidence

- `~/.local/share/loopr/evidence/`: the four `whitespace` runs, `plan-items-20261226/`, `weak-tests-20261226/`. In the two traces I counted (`20261225-190006`, `20261225-225637`) no Work got past attempt 1. Failed second attempts for a test have to come from the other runs, from `docs/plan/2026-12-25-rejected-work-carry-and-criterion-evidence.md`, or from the fifth run.
- Do not open `hidden-tests.rs`, `probes.sh` or `synthesis.md` in the `whitespace-key` folder there. They are the answer key of a comparison that is run again.
- Measuring before designing paid off twice for the weak-tests doc. Keep the scripts out of `docs/`.

## Rules that cost time in this session

- **Paid Claude test runs up to $20 each are pre-approved.** Working rule 6 in the root `CLAUDE.md`. Do not ask. Record it in the doc as `Approved by author: standing approval in CLAUDE.md, <the run> (YYYY-MM-DD)`.
- The key is `escote-anthropic-api-key.age` in `~/repos/scottidler/keep/.env/`. Decrypt it as in `~/repos/.claude/rules/secrets.md` and never print it.
- **When the evidence speaks against something Scott agreed to, tell him before writing it in.** The weak-tests doc changed two agreed points, and he had to ask why: the reviewer names the breaks, not the implementer, and "never" rules are recorded but do not block. I offered to change either one back. He has not asked for that.
- A second panel round needs its open items as lines that begin with `OPEN:` or `DISPUTE:`.
- `scottidler/loopr` is public and its `main` is unprotected: no PR needed. Push only when Scott says so.

## State

- `main` is at `7d498b9e`, pushed, equal to `origin/main`. Probe: `git rev-list --left-right --count origin/main...main` prints `0 0`.
- It holds "every plan item gets an owner" (`c44dccd9` to `7d498b9e`). Not released and not installed.
- Untracked on purpose: this file and the weak-tests doc. `docs/handoff/rattle-gate-lessons.md` and `docs/handoff/retry-from-rejected-bundle-and-criterion-evidence.md` belong to other work: do not stage them.
- Three older bugs around the Director, found by reading and not reproduced, are in `docs/plan/2026-12-25-every-plan-item-gets-an-owner-implementation-notes.md`, Phase 4: a missed shutdown signal, two Directors on one Plan after stall and revive, and two sets of Works after the same during a decomposition. Decide in the doc whether the second one belongs to this change.

## Order after this

1. Build the weak-tests doc, its live test, and the fifth `whitespace` run.
2. Build the Director change.
3. The final audit of the merged branch against the plan, with two reviewers. It is what should catch missing code, such as the symlink write.
4. A `/plan:create` doc as input, one Work per phase. Then the Phase 20 gate.

## Suggested skills

- `handoff` in resume mode, then `plan:create`, which runs `plan:review` itself
- `plan:build` when Scott says so
- `session-recall` if a decision here is unclear: session `0b4bf1b1-f172-402c-85e5-6feb1c0662ce`
