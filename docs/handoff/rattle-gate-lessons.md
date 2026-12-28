# Handoff: gate lessons from rattle for loopr and rwl

Branch: main

Written 2026-12-24. Nothing here has been built. No code, ticket or planning doc exists for any of it.

## Next action

Confirm item 1 below with a failing test in `crates/agents/src/check/tests.rs`: run a check that exceeds its timeout, and assert that it does not count as red code. Then ask Scott which items go into a planning doc (`docs/plan/`, through `/plan:create`).

The order below is a recommendation. Scott has not approved any item.

## Background

- **Rattle** (`~/repos/anthropics/rattle`, HEAD `3237c1496`) is a Rust-like language whose contracts are proved by a proof assistant called AnTT. It is an Apache-2.0 research preview and is not maintained.
- **rwl** is `~/repos/scottidler/ralph-wiggum-loop/main` (HEAD `b0337d3`): fresh-context LLM iterations, with state only on disk.
- **loopr** is this repo (`main`, HEAD `48922c6b`, last code change `c50682a3`).
- Scott asked what loopr and rwl can take from rattle. Take its gate discipline and leave its code.

## Read first

1. `crates/agents/src/check.rs` (module comment, `CheckOutcome`, `is_red`, `run_one`)
2. `crates/tools/src/spawn.rs` (search `timed_out`) and `crates/tools/src/lane.rs` (Heavy lane limits)
3. `crates/integrator/src/validation.rs`, then the validation block of `crates/integrator/src/lib.rs`
4. `docs/design/2026-07-11-verified-swarm.md` (Phase 20 and the open acceptance criteria)
5. `~/repos/anthropics/rattle/skills/rattle/SKILL.md` and `references/large.md` beside it
6. `~/repos/anthropics/rattle/antt/tools/statement-faults/README.md` and `antt/tools/limit-ladder/README.md`
7. In rwl: `src/validation.rs`, `src/progress.rs`, `src/config.rs`, `src/templates/prompt.rs`

## Evidence labels

- **Reproduced**: ran it and saw it.
- **Read**: the code says so. Nothing was run.
- **Idea**: a proposal, with no defect behind it.

## Items, in recommended order

### 1. "Could not tell" is a third result (loopr and rwl)

**What rattle does**
- AnTT exits 0 for accepted, 1 for refused, and 3 when it met a limit and could not tell.
- `limit-ladder` runs correct texts under shrinking limits. It fails if any of them is ever called refused.

**loopr reviewer checks (Read)**
- On a timeout, `spawn.rs` sets `timed_out = true` and `exit_code = -1`, then returns `Ok`.
- `run_one` in `check.rs` copies `exit_code`, sets `spawn_error: None`, and drops `timed_out`.
- `is_red()` is `spawn_error.is_none() && exit_code != 0`, so a timeout counts as red code.
- `reviewer.rs` then treats it as a red check. It skips the environment path (`ReviewerError::CheckEnvironment`: Work goes Blocked, no LLM turn).
- The comment on that path in `crates/loopr/src/daemon/context.rs` gives its purpose: asking the LLM to fix infra "would burn `max_work_attempts` at max cost". Timeouts miss it.
- The Heavy lane defaults to 600 seconds, with a maximum of 1800. `run_one` passes no override.
- A process killed by a signal also becomes `-1` (`code().unwrap_or(-1)`), so an out-of-memory kill has the same problem.

**loopr integrator (Read)**
- `validation.rs` labels a timeout `RunOneResult::Environment`, then folds it into the same `ValidationFailure` as a red exit.
- `lib.rs` rolls back a fresh merge and fails the Bundles with `IntegrationError::ValidationFailed`.
- `crates/loopr/src/daemon/context/integration.rs` marks the Work Blocked and wakes the Director. It handles a timeout and a red exit the same way, and that arm sets no `blocked_reason`.
- The command that timed out is not in `outcomes`, so it leaves no `CheckRun` record.
- **Correction:** the chat answer that led to this doc said the integrator already classes timeouts as environment errors. That holds only inside `run_one`.

**rwl (Read)**
- `run_validation` and `run_gate_command` call `.output()` with no timeout, so a hung command hangs the loop. `src/judge.rs` already has a wall-clock timeout to copy.
- `ValidationResult` has no "could not run" state.

**Probes**
```
git grep -n 'timed_out' -- crates/agents crates/integrator   # no output: neither crate reads it
rg -n 'output\(\)|timeout' ~/repos/scottidler/ralph-wiggum-loop/main/src/validation.rs
```

**Open question**
- Block the Work on the first timeout, or retry once first? Bad code can also cause a timeout (an infinite loop), so a timeout alone does not prove an environment problem.

### 2. Forbid weakening the gate, and protect it (loopr and rwl)

**What rattle does**
- `SKILL.md`: "Never get a pass by weakening a contract, strengthening a `requires`, or adding `proved = False`, `unproved` or `axioms`, unless you were asked to. If a claim can't be proved, say which goal is open and why."
- The rule names each cheat and gives an honest exit.

**Gaps (Read)**
- `crates/context/prompts/agents/implementer/system.pmt` says to fix failures before proposing a Bundle. It has no rule against weakening, skipping or deleting tests. It already has an honest exit (`need_help`).
- The reviewer prompt asks for adequate tests. It does not ask whether existing tests were weakened.
- `crates/agents/src/scope.rs` works per file. The Implementer can still gut a test file inside the allowed scope.
- rwl's prompt has no such rule. Its default protected paths are `.git/`, `.rwl/` and `docs/design/`.
- By default, the agent in rwl can edit `.otto.yml`, the tests and `docs/plan/`. New plans go in `docs/plan/`, so it can edit its own plan.

**Probes**
```
git grep -niE 'weaken|delet.{0,20}test' -- crates/context/prompts   # no output
rg -n -A2 'fn default_protected_paths' ~/repos/scottidler/ralph-wiggum-loop/main/src/config.rs
```

**Open question**
- Protecting every test file blocks legitimate new tests. Two candidates: protect only files that existed at loop start, or allow edits and report them (item 3).

### 3. Print what a pass rests on (loopr and rwl)

- **What rattle does:** it makes assumptions explicit. See `axioms` and `unproved` in `SKILL.md`, and `rattle/docs/THREAT_MODEL.md` for what it trusts.
- **Idea:** compute these from the diff, in code, with no LLM: each added `#[ignore]` or `allow(...)`, each deleted test, each changed check config. Attach the list to loopr's `Review` record and to rwl's iteration result.
- **Related:** the last line of `antt/devloop.sh --landing` names what the run left out, so nobody mistakes a partial run for a full one.
- **Start at:** the `CheckRun` record in `crates/domain/src/check.rs`, the existing pattern for persisted evidence.

### 4. Plant bugs to test the gate (loopr first)

**What rattle does**
- `statement-faults` plants known faults in a copy, builds once, and switches each on with an environment variable.
- It compares which guard caught each fault against `expected.tsv`.
- Verdicts: GREEN 0, RED 1, LOUD 2 (a false statement was admitted), COULD NOT RUN 3.
- If the control fault goes unseen, the run is COULD NOT RUN.
- `references/large.md`, step 12: "Finish by planting bugs, and see each proof fail."

**Two separate uses**
- **Test loopr (Idea):** seed bad Bundles, then record whether the reviewer checks, the LLM verdict or the integrator caught each one. Include a control that must be caught.
- **Test the target's tests (Idea):** mutate the changed lines of a Bundle and require the checks to go red. A surviving mutant points at a change that the tests do not cover.

**Existing pieces**
- rwl has `otto mutants` with `--diff FILE`, plus `.github/workflows/mutants.yml`. That is rwl's own CI. The loops that rwl runs do not use it.
- Comments in its `.otto.yml` record two traps: a RAM-backed `/tmp` that fills up gives a false green, and the tool version must be pinned.
- loopr has no hit for `proptest`, `mutants` or `stateright` in any `.toml` or `.yml`.

### 5. Write failures for the agent that reads them (rwl)

**What rattle does**
- Its output names each open goal, the facts the agent may use, and the text to paste.
- `antt/tools/paste-back/` measures whether that printed text works as printed.

**Defect in rwl (panic Reproduced in isolation)**
- `src/progress.rs` keeps `&output[output.len() - 2000..]`, which cuts by byte. The comment above it says "chars".
- A standalone program with the same expression panicked on `é`: `start byte index 19 is not a char boundary`, exit 101. rwl itself was not run.
- `log_iteration` runs this on every failed validation with more than 2,000 bytes of output, so one badly placed multi-byte character crashes the loop.

**Quality gap (Read)**
- The feedback is a raw tail, so an error printed early in long output is lost.
- `build_prompt` in `src/runner.rs` injects the whole `progress.txt`. No cap was seen.
- **Idea:** keep three lists, following `large.md`: what is settled, what is open, what can be reused.

### 6. Smaller ideas

- **Acceptance criteria:** ask "what could a lazy program return and still pass?" of each criterion, in loopr's decomposer or in `/plan:create`. Source: step 1 of `large.md`.
- **State machine checks:** `crates/derive/src/fsm/validate.rs` checks duplicates and edges. It does not check for unreachable states or dead ends. See the v4 doc in the breadcrumbs.
- **Check command parsing (Read, found on the way):** reviewer checks use `split_whitespace` with no shell, and integrator validation uses `sh -c`. A command with quotes, pipes or `&&` works in the integrator and breaks in the reviewer.

## Do not pursue

- Writing loopr in Rattle, or adding AnTT proofs. Nobody maintains the project, and its `AGENTS.md` says the compiler takes hours to build.
- Things loopr already has: exit codes that an LLM cannot override, persisted evidence, validation required by default, and detection of repeated actions (`crates/agents/src/lifeguard.rs`).

## Link to Phase 20

- Phase 20 is loopr's first run on a non-toy repo. It is still open in the verified-swarm doc, and it requires non-empty reviewer checks.
- Item 1 affects exactly those checks. Fix it before that run.
- Probe: `rg -n '\[ \]' docs/design/2026-07-11-verified-swarm.md`

## Breadcrumbs for further research

**In rattle**
- `antt/docs/soundness-record.md`: attacks on the checker, sorted by kind. Mine it for a taxonomy of gate failures. `antt/docs/soundness-ledger.md` is its short companion.
- `rattle/docs/THREAT_MODEL.md`: read "Misleading contracts" and "Editing during a build", then write down the loopr equivalents.
- `antt/tools/match-faults/`: a second fault planter. Compare it with `statement-faults` to see what generalizes.
- `antt/tools/second-reading/`: reads each text twice with accidental choices flipped, and checks that the meaning holds. Could the same trick test the LLM reviewer (same Bundle, reordered context, same verdict)?
- `antt/tools/sketch-sweep/`: compares a base build and a head build over many partial inputs. A possible model for comparing prompt changes.
- `rattle/examples/zlib` and `rattle/examples/ray_tracer`: a plain version serves as the oracle for a fast one.

**In loopr**
- `git show v4:docs/2026-04-18-fsm-verification-approaches.md`: graph checks, property-based testing and model checking for the state machines. It is on `v4` only.
- `docs/three-tiers-of-broken-implementation.md`: an inventory of code that claims more than it does. Only its opening was read. Use it as a source of faults for item 4.
- `docs/deferred-roadmap.md`: check entries 2.3 (attempt tracking) and 4.2 (AutoResearch harness) before planning items 1 and 4.

**Prior sessions (clyde)**
- `c1d1bb0d`: the 2026-12-19 rattle review. Static reading only. It does not mention loopr or ralph.
- `d954ca65`: 2026-10-06, flagged the v4 state machine doc.

**Vault notes (oracle)**
- `notes/fts5-quoting-fix-and-eval-plan-phases.md`: planted errors plus a `judge_trust` table in second-brain. Closest in-house precedent found for scoring the LLM reviewer in item 4.
- `notes/clyde-relocate-mutation-oom-fix-and-release.md`: mutants that became infinite loops. Read it before you run mutation tests inside a loop.
- `notes/reflex-phased-implementation-scaffold-override.md` and `notes/topic-map-extension-fallback-phased-delivery.md`: the manual break-on-purpose habit that item 4 automates.
- `notes/ralph-wiggum-loop.md`: research summary of the technique.
- `notes/ian-mceachern-conductor-ralph-skill-coupling.md`: another ralph implementation.
- `notes/loopr-overview.md`: describes v3 and is out of date.

**Not checked**
- `~/repos/tatari-tv/ralph-wiggum-loop` is a separate copy with newer commits (`2265589`, 2026-12-21). Find out which copy is canonical, and whether the rwl findings apply there, before you fix anything.
- Nobody searched outside literature. Topics: mutation testing of LLM-written tests, reward hacking in coding agents, three-valued verdicts in CI.

## State that can go stale

- The layout of this repo changed on 2026-12-24, from a bare repo with worktrees to one plain checkout. Older docs that name `loopr/main`, `loopr/v4` or `loopr/v5` as directories are out of date. The branches still exist.
- Nothing was fetched. Remote refs are as of the last local fetch.
- `docs/handoff-2026-07-13.md` covers different, finished work.

## Suggested skills

- `/plan:create`: once Scott picks the items.
- `/plan:review`: after the draft.
- `session-recall`: to open the two sessions above.
- `scour`: for the outside literature.
